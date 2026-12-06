//! Checks on Vorbis header packets, before lewton reads them.
//!
//! lewton trusts the header it is given. A comment count or a codebook's
//! entries and dimensions size its buffers (a failed allocation ends the
//! process), a floor 0 with a zero bark map loops forever on the first audio
//! packet, and a dozen other setup values (a floor 0 order under 2, a book
//! index one past the books, a codebook with no used entries read as a class
//! book, ...) panic it. Under the workspace's `panic = "abort"` a panic is the
//! end of the process. So the comment packet is parsed here (lewton's reader is
//! not used) and the setup packet is walked field for field as lewton reads
//! it, refusing each of those cases first.

use crate::{Error, Limits, Tag, keep_tag};

/// The most codebook entries one codebook, and the whole setup, may declare.
const ENTRIES_EACH: u64 = 1 << 20;
const ENTRIES_ALL: u64 = 1 << 22;
/// The most vector-lookup values (entries x dimensions) a setup may declare.
const LOOKUP_ALL: u64 = 1 << 24;

fn bad(why: &str) -> Error {
    Error::Bad(format!("Vorbis header: {why}"))
}

/// The comment header: its vendor and the tags that fit the ceilings. Every
/// length is checked against the packet before anything is made from it.
pub(crate) fn comment(packet: &[u8], limits: &Limits) -> Result<(String, Vec<Tag>), Error> {
    if packet.len() < 7 || packet[0] != 3 || &packet[1..7] != b"vorbis" {
        return Err(bad("not a comment header"));
    }
    let mut at = 7usize;
    let word = |at: &mut usize| -> Result<usize, Error> {
        let b = packet.get(*at..*at + 4).ok_or(Error::Truncated)?;
        *at += 4;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    let vendor_len = word(&mut at)?;
    if vendor_len > packet.len() - at {
        return Err(bad("the vendor string is longer than the packet"));
    }
    let vendor = String::from_utf8_lossy(&packet[at..at + vendor_len]).into_owned();
    at += vendor_len;
    let count = word(&mut at)?;
    // Each comment is at least its own four length bytes.
    if count > (packet.len() - at) / 4 {
        return Err(bad("more comments than the packet can hold"));
    }
    let mut tags = Vec::new();
    for _ in 0..count {
        let len = word(&mut at)?;
        if len > packet.len() - at {
            return Err(bad("a comment is longer than the packet"));
        }
        // A comment that is not UTF-8 text, or has no `=`, is skipped (as
        // lewton and other decoders do), not fatal.
        if let Ok(text) = std::str::from_utf8(&packet[at..at + len])
            && let Some((key, value)) = text.split_once('=')
        {
            keep_tag(&mut tags, key, value, limits);
        }
        at += len;
    }
    match packet.get(at) {
        Some(b) if b & 1 == 1 => Ok((vendor, tags)),
        Some(_) => Err(bad("the comment header's framing bit is not set")),
        None => Err(Error::Truncated),
    }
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

    fn flag(&mut self) -> Result<bool, Error> {
        Ok(self.take(1)? == 1)
    }
}

/// What the rest of the setup needs to know of a codebook.
struct Book {
    dims: u64,
    entries: u64,
    used: u64,
    lookup: bool,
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

/// One codebook: counts and tables that a later allocation is sized from,
/// each checked against what the packet could actually hold.
fn codebook(b: &mut Bits, entries_all: &mut u64, lookup_all: &mut u64) -> Result<Book, Error> {
    if b.take(24)? != 0x56_43_42 {
        return Err(bad("a codebook lacks its sync pattern"));
    }
    let dims = u64::from(b.take(16)?);
    let entries = u64::from(b.take(24)?);
    if entries > ENTRIES_EACH {
        return Err(Error::TooBig("Vorbis codebook entries"));
    }
    *entries_all += entries;
    if *entries_all > ENTRIES_ALL {
        return Err(Error::TooBig("Vorbis codebook entries"));
    }
    let mut used = 0u64;
    if !b.flag()? {
        // Unordered: a length (and maybe a flag) for every entry.
        let sparse = b.flag()?;
        let each = if sparse { 1 } else { 5 };
        if entries * each > b.left() {
            return Err(Error::Truncated);
        }
        for _ in 0..entries {
            if !sparse || b.flag()? {
                b.take(5)?;
                used += 1;
            }
        }
    } else {
        let mut length = b.take(5)? + 1;
        let mut seen = 0u64;
        while seen < entries {
            // A codeword longer than 32 bits cannot be built.
            if length > 32 {
                return Err(bad("a codeword is longer than 32 bits"));
            }
            let width = 64 - (entries - seen).leading_zeros();
            seen += u64::from(b.take(width)?);
            length += 1;
        }
        if seen > entries {
            return Err(bad("a codebook's lengths run past its entries"));
        }
        used = entries;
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
        *lookup_all = lookup_all.saturating_add(table);
        if *lookup_all > LOOKUP_ALL {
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
    Ok(Book {
        dims,
        entries,
        used,
        lookup: kind != 0,
    })
}

/// A book a floor or residue decodes symbols from: it must exist and have a
/// used entry (lewton panics reading a tree with none).
fn symbols(books: &[Book], i: usize) -> Result<&Book, Error> {
    match books.get(i) {
        Some(book) if book.used > 0 => Ok(book),
        Some(_) => Err(bad(
            "a floor or residue reads a codebook with no used entries",
        )),
        None => Err(bad("a floor or residue names a codebook that is not there")),
    }
}

/// A book that gives vectors (floor 0's, a residue pass's): symbols, a lookup
/// table and at least one dimension.
fn vectors(books: &[Book], i: usize) -> Result<(), Error> {
    let book = symbols(books, i)?;
    if !book.lookup || book.dims == 0 {
        return Err(bad("a floor or residue book has no vector table"));
    }
    Ok(())
}

fn floor(b: &mut Bits, books: &[Book]) -> Result<(), Error> {
    match b.take(16)? {
        0 => {
            let order = b.take(8)?;
            let rate = b.take(16)?;
            let bark = b.take(16)?;
            let amplitude_bits = b.take(6)?;
            b.take(8)?;
            let n = b.take(4)? + 1;
            // An order under 2 underflows lewton's curve; a zero rate or bark
            // map makes its cosines NaN, which loops forever; 31 bits or more
            // of amplitude overflows its divisor.
            if order < 2 || rate == 0 || bark == 0 || amplitude_bits > 30 {
                return Err(bad("a floor 0 has a value lewton cannot decode"));
            }
            for _ in 0..n {
                vectors(books, b.take(8)? as usize)?;
            }
        }
        1 => {
            let partitions = b.take(5)?;
            let mut classes = Vec::new();
            let mut max: i32 = -1;
            for _ in 0..partitions {
                let class = b.take(4)?;
                max = max.max(class as i32);
                classes.push(class as usize);
            }
            let mut dims = Vec::new();
            let mut sub_books = Vec::new();
            for _ in 0..=max {
                dims.push(b.take(3)? + 1);
                let sub = b.take(2)?;
                if sub != 0 {
                    symbols(books, b.take(8)? as usize)?;
                }
                for _ in 0..1u32 << sub {
                    // One more than the book, so that 0 is "none".
                    let book = i32::try_from(b.take(8)?).unwrap_or(0) - 1;
                    if book >= 0 {
                        symbols(books, book as usize)?;
                        sub_books.push(book as usize);
                    }
                }
            }
            // A decoded Y must stay under the floor's range (256, 128, 86 or
            // 64 for multipliers 1 to 4): lewton's curve arithmetic overflows
            // on one at or above it, and a subclass book's entry number is a Y.
            let range = [256u64, 128, 86, 64][b.take(2)? as usize];
            if sub_books.iter().any(|&i| books[i].entries > range) {
                return Err(bad(
                    "a floor 1 subclass book has more entries than the floor's range",
                ));
            }
            let rangebits = b.take(4)?;
            let values = 2 + classes.iter().map(|&c| dims[c]).sum::<u32>();
            if values > 65 {
                return Err(bad("a floor 1 has more than 65 values"));
            }
            let mut xs = vec![0, 1u32 << rangebits];
            for &c in &classes {
                for _ in 0..dims[c] {
                    xs.push(b.take(rangebits)?);
                }
            }
            xs.sort_unstable();
            if xs.windows(2).any(|w| w[0] == w[1]) {
                return Err(bad("a floor 1 repeats an x value"));
            }
        }
        _ => return Err(bad("a floor is not type 0 or 1")),
    }
    Ok(())
}

fn residue(b: &mut Bits, books: &[Book]) -> Result<(), Error> {
    if b.take(16)? > 2 {
        return Err(bad("a residue is not type 0, 1 or 2"));
    }
    let begin = b.take(24)?;
    let end = b.take(24)?;
    if begin > end {
        return Err(bad("a residue ends before it begins"));
    }
    b.take(24)?;
    let classes = b.take(6)? + 1;
    let classbook = b.take(8)? as usize;
    let mut cascade = Vec::new();
    for _ in 0..classes {
        let low = b.take(3)?;
        let high = if b.flag()? { b.take(5)? } else { 0 };
        cascade.push((high << 3) | low);
    }
    for c in cascade {
        // lewton reads the books of bits 0 to 6 only; bit 7 would be unchecked.
        if c & 0x80 != 0 {
            return Err(bad("a residue cascade has bit 7 set"));
        }
        for i in 0..7 {
            if c & (1 << i) != 0 {
                vectors(books, b.take(8)? as usize)?;
            }
        }
    }
    symbols(books, classbook)?;
    Ok(())
}

fn mapping(b: &mut Bits, channels: u32, floors: u32, residues: u32) -> Result<(), Error> {
    if b.take(16)? != 0 {
        return Err(bad("a mapping is not type 0"));
    }
    let submaps = if b.flag()? { b.take(4)? + 1 } else { 1 };
    let steps = if b.flag()? { b.take(8)? + 1 } else { 0 };
    let width = 32 - (channels - 1).leading_zeros();
    for _ in 0..steps {
        let magnitude = b.take(width)?;
        let angle = b.take(width)?;
        if angle == magnitude || magnitude >= channels || angle >= channels {
            return Err(bad("a channel coupling names a bad channel"));
        }
    }
    if b.take(2)? != 0 {
        return Err(bad("a mapping's reserved bits are set"));
    }
    if submaps > 1 {
        for _ in 0..channels {
            if b.take(4)? >= submaps {
                return Err(bad("a channel is muxed to a submap that is not there"));
            }
        }
    }
    for _ in 0..submaps {
        b.take(8)?;
        if b.take(8)? >= floors || b.take(8)? >= residues {
            return Err(bad("a submap names a floor or residue that is not there"));
        }
    }
    Ok(())
}

/// The setup header, all of it, as lewton reads it.
pub(crate) fn setup(packet: &[u8], channels: u8) -> Result<(), Error> {
    if packet.len() < 7 || packet[0] != 5 || &packet[1..7] != b"vorbis" {
        return Err(bad("not a setup header"));
    }
    let mut b = Bits {
        data: &packet[7..],
        at: 0,
    };
    let count = b.take(8)? + 1;
    let (mut entries_all, mut lookup_all) = (0u64, 0u64);
    let mut books = Vec::new();
    for _ in 0..count {
        books.push(codebook(&mut b, &mut entries_all, &mut lookup_all)?);
    }
    for _ in 0..b.take(6)? + 1 {
        if b.take(16)? != 0 {
            return Err(bad("a time domain transform is not type 0"));
        }
    }
    let floors = b.take(6)? + 1;
    for _ in 0..floors {
        floor(&mut b, &books)?;
    }
    let residues = b.take(6)? + 1;
    for _ in 0..residues {
        residue(&mut b, &books)?;
    }
    let mappings = b.take(6)? + 1;
    for _ in 0..mappings {
        mapping(&mut b, u32::from(channels), floors, residues)?;
    }
    for _ in 0..b.take(6)? + 1 {
        b.take(1)?;
        let (window, transform) = (b.take(16)?, b.take(16)?);
        if window != 0 || transform != 0 || b.take(8)? >= mappings {
            return Err(bad(
                "a mode is not window 0, transform 0 on a mapping that exists",
            ));
        }
    }
    if !b.flag()? {
        return Err(bad("the setup header's framing bit is not set"));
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
