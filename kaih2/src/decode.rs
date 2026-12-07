//! The HPACK decoder (RFC 7541 section 6).

use alloc::vec::Vec;

use crate::table::Table;
use crate::{Error, Field, Limits, huff};

/// Reads blocks of HPACK, one at a time, in the order the peer sent them. Holds
/// the dynamic table. After any error it refuses every later block.
pub struct Decoder {
    table: Table,
    limits: Limits,
    /// The largest size update the peer may send: what we advertised.
    allowed: usize,
    /// A shrink was made and the peer has not yet sent the update for it.
    need_update: bool,
    broken: bool,
    name_buf: Vec<u8>,
    val_buf: Vec<u8>,
    work: u64,
}

impl Decoder {
    /// A decoder with the protocol's starting table of 4096 octets. Apply
    /// `limits.max_table_size` (or any smaller value) with
    /// [`set_max_table_size`](Self::set_max_table_size) when the peer has
    /// acknowledged our SETTINGS.
    pub fn new(limits: Limits) -> Self {
        Decoder {
            table: Table::new(crate::DEFAULT_TABLE_SIZE),
            limits,
            allowed: crate::DEFAULT_TABLE_SIZE,
            need_update: false,
            broken: false,
            name_buf: Vec::new(),
            val_buf: Vec::new(),
            work: 0,
        }
    }

    /// Steps taken so far: one per input octet read, one per Huffman bit
    /// walked, one per entry evicted, and one per octet copied into a buffer
    /// or the table.
    pub fn work(&self) -> u64 {
        self.work
    }

    /// The dynamic table's size now, in the RFC's measure (name + value + 32).
    pub fn table_size(&self) -> usize {
        self.table.size()
    }

    /// Entries in the dynamic table now.
    pub fn table_len(&self) -> usize {
        self.table.len()
    }

    /// Change what the peer may send: call it when the peer acknowledges our
    /// SETTINGS_HEADER_TABLE_SIZE, so every later block was sent under it. If
    /// the table shrinks, the next block must open with a size update (no
    /// larger than `n`, as every update must be) or it is
    /// [`Error::MissingSizeUpdate`], the rule nghttp2 applies. A value above
    /// `limits.max_table_size` is refused.
    pub fn set_max_table_size(&mut self, n: usize) -> Result<(), Error> {
        if n > self.limits.max_table_size {
            return Err(Error::SizeUpdateTooLarge);
        }
        self.allowed = n;
        if n < self.table.max() {
            self.work += self.table.resize(n) as u64;
            self.need_update = true;
        }
        Ok(())
    }

    /// Decode one header block, calling `f` for each field in order. A field
    /// is handed over once it is within the header list cap, so on an error
    /// `f` may already have seen the fields before it.
    pub fn decode<F: FnMut(Field<'_>)>(&mut self, block: &[u8], mut f: F) -> Result<(), Error> {
        if self.broken {
            return Err(Error::Broken);
        }
        let r = self.run(block, &mut f);
        self.broken = r.is_err();
        r
    }

    fn run(&mut self, block: &[u8], f: &mut dyn FnMut(Field<'_>)) -> Result<(), Error> {
        let (mut pos, mut list, mut first) = (0usize, 0usize, true);
        while pos < block.len() {
            let b = block[pos];
            if b & 0xE0 == 0x20 {
                // A dynamic table size update: only before any field.
                if !first {
                    return Err(Error::SizeUpdateNotFirst);
                }
                let n = int(block, &mut pos, 5, &mut self.work)? as usize;
                if n > self.allowed {
                    return Err(Error::SizeUpdateTooLarge);
                }
                self.work += self.table.resize(n) as u64;
                self.need_update = false;
                continue;
            }
            if self.need_update {
                return Err(Error::MissingSizeUpdate);
            }
            first = false;
            // Every field costs 32 octets of overhead, then its name, then its
            // value, charged as each becomes known so that nothing large is
            // copied for a field the cap already refuses.
            list = charge(list, 32, &self.limits)?;
            if b & 0x80 != 0 {
                let i = int(block, &mut pos, 7, &mut self.work)? as usize;
                let (name, value) = self.table.get(i)?;
                list = charge(list, name.len() + value.len(), &self.limits)?;
                f(Field {
                    name,
                    value,
                    never_indexed: false,
                });
                continue;
            }
            let (prefix, add, never) = match b & 0xF0 {
                0x40..=0x70 => (6, true, false),
                0x10 => (4, false, true),
                _ => (4, false, false),
            };
            let i = int(block, &mut pos, prefix, &mut self.work)? as usize;
            let (lim, w) = (self.limits.max_string, &mut self.work);
            if i == 0 {
                string(block, &mut pos, &mut self.name_buf, lim, w)?;
                list = charge(list, self.name_buf.len(), &self.limits)?;
            } else {
                let name = self.table.get(i)?.0;
                list = charge(list, name.len(), &self.limits)?;
                if add {
                    // The table may evict this entry when the field is added.
                    self.name_buf.clear();
                    self.name_buf.extend_from_slice(name);
                    *w += name.len() as u64;
                }
            }
            string(block, &mut pos, &mut self.val_buf, lim, w)?;
            list = charge(list, self.val_buf.len(), &self.limits)?;
            let name = if i != 0 && !add {
                self.table.get(i)?.0
            } else {
                &self.name_buf
            };
            f(Field {
                name,
                value: &self.val_buf,
                never_indexed: never,
            });
            if add {
                self.work += (self.name_buf.len() + self.val_buf.len()) as u64;
                self.work += self.table.insert(&self.name_buf, &self.val_buf) as u64;
            }
        }
        Ok(())
    }
}

/// Add `n` to the running header list size, refusing past the cap.
fn charge(list: usize, n: usize, lim: &Limits) -> Result<usize, Error> {
    match list.checked_add(n) {
        Some(t) if t <= lim.max_header_list => Ok(t),
        _ => Err(Error::HeaderListTooLarge),
    }
}

/// An integer with an `n`-bit prefix (RFC 7541 5.1), starting at `block[*pos]`.
/// At most five continuation octets, and the value must fit 32 bits.
pub(crate) fn int(block: &[u8], pos: &mut usize, n: u32, work: &mut u64) -> Result<u32, Error> {
    let max = (1u32 << n) - 1;
    let first = *block.get(*pos).ok_or(Error::Truncated)?;
    *pos += 1;
    *work += 1;
    let mut v = (first as u32) & max;
    if v < max {
        return Ok(v);
    }
    let mut shift = 0u32;
    loop {
        let b = *block.get(*pos).ok_or(Error::Truncated)?;
        *pos += 1;
        *work += 1;
        if shift > 28 {
            return Err(Error::IntegerOverflow);
        }
        let add = ((b & 0x7F) as u64) << shift;
        let sum = v as u64 + add;
        if sum > u32::MAX as u64 {
            return Err(Error::IntegerOverflow);
        }
        v = sum as u32;
        if b & 0x80 == 0 {
            return Ok(v);
        }
        shift += 7;
    }
}

/// A string literal (RFC 7541 5.2) at `block[*pos]`, into `buf`.
fn string(
    block: &[u8],
    pos: &mut usize,
    buf: &mut Vec<u8>,
    cap: usize,
    work: &mut u64,
) -> Result<(), Error> {
    let huffman = *block.get(*pos).ok_or(Error::Truncated)? & 0x80 != 0;
    let len = int(block, pos, 7, work)? as usize;
    if len > block.len() - *pos {
        return Err(Error::Truncated);
    }
    if len > cap {
        return Err(Error::StringTooLong);
    }
    let raw = &block[*pos..*pos + len];
    *pos += len;
    if huffman {
        huff::decode(raw, buf, cap, work)?;
    } else {
        buf.clear();
        buf.extend_from_slice(raw);
        *work += len as u64;
    }
    Ok(())
}
