//! Checks on Vorbis header packets, before lewton reads them.
//!
//! lewton sizes buffers from fields in the packet: the comment header's vendor
//! length and comment count (up to 4 Gi each) and a codebook's entry and
//! dimension counts. An allocation that fails ends the process, which no catch
//! can stop, so a lying header must be refused first. Each walk below is the
//! reader's own, only as far as the sizes go.

use crate::Error;

/// The most codebook entries one codebook, and the whole setup, may declare.
const ENTRIES_EACH: u64 = 1 << 20;
const ENTRIES_ALL: u64 = 1 << 22;
/// The most vector-lookup values (entries x dimensions) a setup may declare.
const LOOKUP_ALL: u64 = 1 << 24;

fn bad(why: &str) -> Error {
    Error::Bad(format!("Vorbis header: {why}"))
}

/// The comment header: every length must fit inside the packet.
pub(crate) fn comment(packet: &[u8]) -> Result<(), Error> {
    let mut at = 7usize; // type byte and "vorbis"
    let word = |at: &mut usize| -> Result<usize, Error> {
        let b = packet.get(*at..*at + 4).ok_or(Error::Truncated)?;
        *at += 4;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    let vendor = word(&mut at)?;
    if vendor > packet.len() - at {
        return Err(bad("the vendor string is longer than the packet"));
    }
    at += vendor;
    let count = word(&mut at)?;
    // Each comment is at least its own four length bytes.
    if count > (packet.len() - at) / 4 {
        return Err(bad("more comments than the packet can hold"));
    }
    for _ in 0..count {
        let len = word(&mut at)?;
        if len > packet.len() - at {
            return Err(bad("a comment is longer than the packet"));
        }
        at += len;
    }
    Ok(())
}

struct Bits<'a> {
    data: &'a [u8],
    at: u64,
}

impl Bits<'_> {
    fn left(&self) -> u64 {
        self.data.len() as u64 * 8 - self.at
    }

    /// `n` bits (up to 32), least significant first.
    fn take(&mut self, n: u32) -> Result<u32, Error> {
        if u64::from(n) > self.left() {
            return Err(Error::Truncated);
        }
        let mut v = 0u64;
        for i in 0..n {
            let bit = (self.data[(self.at >> 3) as usize] >> (self.at & 7)) & 1;
            v |= u64::from(bit) << i;
            self.at += 1;
        }
        Ok(v as u32)
    }
}

/// The largest `r` with `r^dims <= entries` (Vorbis's `lookup1_values`).
fn root(entries: u64, dims: u64) -> u64 {
    if dims == 0 {
        return u64::MAX;
    }
    let fits = |r: u64| {
        let mut p = 1u64;
        for _ in 0..dims {
            p = match p.checked_mul(r) {
                Some(p) if p <= entries => p,
                _ => return false,
            };
            if p <= 1 {
                break;
            }
        }
        r <= 1 || p <= entries
    };
    let mut r = (entries as f64).powf(1.0 / dims as f64) as u64;
    while fits(r + 1) {
        r += 1;
    }
    while r > 0 && !fits(r) {
        r -= 1;
    }
    r
}

/// The setup header's codebooks: counts and tables that a later allocation is
/// sized from, each checked against what the packet could actually hold.
pub(crate) fn setup(packet: &[u8]) -> Result<(), Error> {
    let data = packet.get(7..).ok_or(Error::Truncated)?;
    let mut b = Bits { data, at: 0 };
    let books = b.take(8)? + 1;
    let (mut entries_all, mut lookup_all) = (0u64, 0u64);
    for _ in 0..books {
        if b.take(24)? != 0x56_43_42 {
            return Err(bad("a codebook lacks its sync pattern"));
        }
        let dims = u64::from(b.take(16)?);
        let entries = u64::from(b.take(24)?);
        if entries > ENTRIES_EACH {
            return Err(Error::TooBig("Vorbis codebook entries"));
        }
        entries_all += entries;
        if entries_all > ENTRIES_ALL {
            return Err(Error::TooBig("Vorbis codebook entries"));
        }
        if b.take(1)? == 0 {
            // Unordered: a length (and maybe a flag) for every entry.
            let sparse = b.take(1)? == 1;
            let each = if sparse { 1 } else { 5 };
            if entries * each > b.left() {
                return Err(Error::Truncated);
            }
            for _ in 0..entries {
                if !sparse || b.take(1)? == 1 {
                    b.take(5)?;
                }
            }
        } else {
            b.take(5)?;
            let mut seen = 0u64;
            while seen < entries {
                let left = entries - seen;
                let width = 64 - left.leading_zeros();
                seen += u64::from(b.take(width)?);
            }
            if seen > entries {
                return Err(bad("a codebook's lengths run past its entries"));
            }
        }
        let kind = b.take(4)?;
        if kind > 2 {
            return Err(bad("a codebook lookup type is not 0, 1 or 2"));
        }
        if kind != 0 {
            b.take(32)?;
            b.take(32)?;
            let width = u64::from(b.take(4)?) + 1;
            b.take(1)?;
            // lewton makes a table of entries x dimensions values from this.
            let table = entries.saturating_mul(dims);
            lookup_all = lookup_all.saturating_add(table);
            if lookup_all > LOOKUP_ALL {
                return Err(Error::TooBig("Vorbis codebook lookup"));
            }
            let values = if kind == 1 {
                root(entries, dims)
            } else {
                table
            };
            if values.saturating_mul(width) > b.left() {
                return Err(Error::Truncated);
            }
            for _ in 0..values {
                b.take(width as u32)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::root;

    #[test]
    fn roots() {
        assert_eq!(root(1025, 10), 2);
        assert_eq!(root(1024, 10), 2);
        assert_eq!(root(1023, 10), 1);
        assert_eq!(root(3125, 5), 5);
        assert_eq!(root(3124, 5), 4);
        assert_eq!(root(1, 1), 1);
        assert_eq!(root(0, 15), 0);
        assert_eq!(root(400, 0), u64::MAX);
    }
}
