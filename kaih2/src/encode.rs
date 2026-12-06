//! The HPACK encoder (RFC 7541 section 6), for tests and for the sending side.

use alloc::vec::Vec;

use crate::table::Table;
use crate::{DEFAULT_TABLE_SIZE, ENCODER_TABLE_CAP, huff};

/// How a field is entered in the dynamic table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Indexing {
    /// Add it (and use an existing entry if the whole field is there).
    Add,
    /// A literal, not added.
    Without,
    /// A literal, not added, and not to be added by anyone downstream
    /// (passwords, cookies).
    Never,
}

/// When strings are Huffman coded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Huffman {
    Never,
    Always,
    /// Only when it is shorter.
    Smaller,
}

/// Writes blocks of HPACK. Holds the dynamic table the peer's decoder holds.
pub struct Encoder {
    table: Table,
    pub huffman: Huffman,
    /// The smallest size set since the last block, and the latest.
    pending: Option<(usize, usize)>,
}

impl Encoder {
    /// An encoder with the protocol's starting table of 4096 octets (RFC 9113
    /// 4.3.1). Apply the peer's SETTINGS_HEADER_TABLE_SIZE with
    /// [`set_max_table_size`](Self::set_max_table_size).
    pub fn new(huffman: Huffman) -> Self {
        Encoder {
            table: Table::new(DEFAULT_TABLE_SIZE),
            huffman,
            pending: None,
        }
    }

    /// Apply the peer's SETTINGS_HEADER_TABLE_SIZE: the table becomes the
    /// smaller of that and [`ENCODER_TABLE_CAP`], and the next block opens with
    /// the size update(s) that tell the peer (RFC 7541 4.2), the smallest first
    /// if it went down and up again. Nothing is signalled if the size does not
    /// change.
    pub fn set_max_table_size(&mut self, peer: usize) {
        let n = peer.min(ENCODER_TABLE_CAP);
        if n == self.table.max() {
            return;
        }
        let low = self.pending.map_or(n, |(low, _)| low.min(n));
        self.pending = Some((low, n));
        self.table.resize(n);
    }

    /// Entries in the dynamic table now.
    pub fn table_len(&self) -> usize {
        self.table.len()
    }

    /// Append one block for `fields` to `out`.
    pub fn encode<'a, I>(&mut self, fields: I, out: &mut Vec<u8>)
    where
        I: IntoIterator<Item = (&'a [u8], &'a [u8], Indexing)>,
    {
        if let Some((low, last)) = self.pending.take() {
            if low != last {
                put_int(out, 0x20, 5, low as u32);
            }
            put_int(out, 0x20, 5, last as u32);
        }
        for (name, value, how) in fields {
            let (whole, by_name) = self.table.find(name, value);
            match (how, whole) {
                (Indexing::Add, Some(i)) => put_int(out, 0x80, 7, i as u32),
                _ => {
                    let (lead, prefix) = match how {
                        Indexing::Add => (0x40, 6),
                        Indexing::Without => (0x00, 4),
                        Indexing::Never => (0x10, 4),
                    };
                    match by_name {
                        Some(i) => put_int(out, lead, prefix, i as u32),
                        None => {
                            put_int(out, lead, prefix, 0);
                            self.string(name, out);
                        }
                    }
                    self.string(value, out);
                    if how == Indexing::Add {
                        self.table.insert(name, value);
                    }
                }
            }
        }
    }

    fn string(&self, s: &[u8], out: &mut Vec<u8>) {
        let h = match self.huffman {
            Huffman::Never => false,
            Huffman::Always => true,
            Huffman::Smaller => huff::encoded_len(s) < s.len(),
        };
        if h {
            put_int(out, 0x80, 7, huff::encoded_len(s) as u32);
            huff::encode(s, out);
        } else {
            put_int(out, 0, 7, s.len() as u32);
            out.extend_from_slice(s);
        }
    }
}

/// An integer with an `n`-bit prefix under the bits of `lead` (RFC 7541 5.1).
fn put_int(out: &mut Vec<u8>, lead: u8, n: u32, v: u32) {
    let max = (1u32 << n) - 1;
    if v < max {
        out.push(lead | v as u8);
        return;
    }
    out.push(lead | max as u8);
    let mut rest = v - max;
    while rest >= 128 {
        out.push((rest % 128) as u8 | 0x80);
        rest /= 128;
    }
    out.push(rest as u8);
}
