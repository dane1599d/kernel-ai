//! The spill region's table of files: two copies at its start, written in turn,
//! each with a sequence number and a checksum. A write torn by a power cut (a
//! 4 KiB table on a disk of 512-byte sectors lands a sector at a time) spoils
//! only the copy being written; the other still holds the table as it was
//! before, which names every file on the disk then. A file is named before its
//! first byte is written and unnamed only after its zeros take, so the older
//! table names at least every file the disk can still hold.

use super::Extent;
use alloc::vec;
use alloc::vec::Vec;

/// A table copy's first bytes.
const MAGIC: [u8; 8] = *b"kaispil2";
/// The table copy's header: magic, sequence, count, a word kept zero, checksum.
const HEAD: usize = 32;
/// An entry: a file's offset and its room, little-endian.
const ENTRY: usize = 16;
/// One copy takes at least this much.
pub const TABLE_MIN: u64 = 4096;

/// One copy's room: whole blocks, at least [`TABLE_MIN`].
pub fn table_room(block: u64) -> u64 {
    TABLE_MIN.div_ceil(block) * block
}

/// Where files may start: past both copies.
pub fn first_file(block: u64) -> u64 {
    2 * table_room(block)
}

/// A table read back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Table {
    pub seq: u64,
    pub files: Vec<Extent>,
}

fn fnv(parts: &[&[u8]]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for part in parts {
        for byte in *part {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}

/// The copy of table `seq` naming `files`, `room` bytes; none if they do not fit.
pub(super) fn encode(seq: u64, files: &[Extent], room: usize) -> Option<Vec<u8>> {
    if HEAD + ENTRY * files.len() > room {
        return None;
    }
    let mut copy = vec![0u8; room];
    copy[..8].copy_from_slice(&MAGIC);
    copy[8..16].copy_from_slice(&seq.to_le_bytes());
    copy[16..20].copy_from_slice(&(files.len() as u32).to_le_bytes());
    for (i, file) in files.iter().enumerate() {
        let at = HEAD + ENTRY * i;
        copy[at..at + 8].copy_from_slice(&file.at.to_le_bytes());
        copy[at + 8..at + 16].copy_from_slice(&file.room.to_le_bytes());
    }
    let end = HEAD + ENTRY * files.len();
    let sum = fnv(&[&copy[..24], &copy[HEAD..end]]);
    copy[24..32].copy_from_slice(&sum.to_le_bytes());
    Some(copy)
}

/// A copy read back, if it is one whole: its magic, count and checksum hold.
pub(super) fn decode(copy: &[u8]) -> Option<Table> {
    if copy.len() < HEAD || copy[..8] != MAGIC {
        return None;
    }
    let word = |at: usize| u64::from_le_bytes(copy[at..at + 8].try_into().unwrap());
    let count = u32::from_le_bytes(copy[16..20].try_into().unwrap()) as usize;
    let end = count.checked_mul(ENTRY)?.checked_add(HEAD)?;
    if end > copy.len() || word(24) != fnv(&[&copy[..24], &copy[HEAD..end]]) {
        return None;
    }
    let files = (0..count)
        .map(|i| Extent {
            at: word(HEAD + ENTRY * i),
            room: word(HEAD + ENTRY * i + 8),
        })
        .collect();
    Some(Table {
        seq: word(8),
        files,
    })
}

/// The newer of two copies that read whole: none for a region with no table
/// yet (or none of ours).
pub(super) fn newest(a: &[u8], b: &[u8]) -> Option<Table> {
    match (decode(a), decode(b)) {
        (Some(a), Some(b)) => Some(if a.seq >= b.seq { a } else { b }),
        (one, other) => one.or(other),
    }
}

/// The table two copies hold: the newer that reads whole, none for a region
/// with no table yet. `Err` when both are ours (their magic) but neither reads
/// whole: what they named is unknown, so the region is left alone.
pub(super) fn read(a: &[u8], b: &[u8]) -> Result<Option<Table>, ()> {
    match newest(a, b) {
        Some(table) => Ok(Some(table)),
        None if a.starts_with(&MAGIC) && b.starts_with(&MAGIC) => Err(()),
        None => Ok(None),
    }
}

/// Whether `file` can be zeroed on a region of `size` bytes and `block`: whole
/// blocks, past the table, inside the region, with no overflow. One that
/// cannot is kept named, never dropped: the region may be larger than probed.
pub(super) fn zeroable(file: Extent, block: u64, size: u64) -> bool {
    file.room > 0
        && file.at.is_multiple_of(block)
        && file.room.is_multiple_of(block)
        && file.at >= first_file(block)
        && file
            .at
            .checked_add(file.room)
            .is_some_and(|end| end <= size)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(at: u64, room: u64) -> Extent {
        Extent { at, room }
    }

    #[test]
    fn a_copy_reads_back_and_the_newer_wins() {
        let files = [file(8192, 4096), file(16384, 8192)];
        let old = encode(4, &files[..1], 4096).unwrap();
        let new = encode(5, &files, 4096).unwrap();
        assert_eq!(decode(&new).unwrap().files, files);
        assert_eq!(newest(&old, &new).unwrap().seq, 5);
        assert_eq!(newest(&new, &old).unwrap().seq, 5);
        assert_eq!(newest(&[0; 4096], &[0; 4096]), None);
        assert!(encode(1, &[file(0, 1); 300], 4096).is_none());
    }

    /// A torn write spoils its own copy alone; the other is the table before.
    #[test]
    fn a_torn_copy_reads_as_none_and_the_other_stands() {
        let before = encode(6, &[file(8192, 4096)], 4096).unwrap();
        let mut torn = encode(7, &[file(8192, 4096), file(12288, 4096)], 4096).unwrap();
        // Its first sector reached the disk; the rest is what was there.
        torn[512..].copy_from_slice(&before[512..]);
        torn[40..48].fill(0xff);
        assert_eq!(decode(&torn), None);
        assert_eq!(newest(&before, &torn).unwrap().seq, 6);
        // A count past the copy, or one that overflows, is no table.
        let mut big = before.clone();
        big[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(decode(&big), None);
    }

    /// Two copies of ours that neither read whole are no table to trust: the
    /// region is left alone. One alone, torn on its first write, is no table.
    #[test]
    fn two_spoiled_copies_are_unreadable() {
        let mut a = encode(1, &[file(8192, 4096)], 4096).unwrap();
        let mut b = encode(2, &[file(8192, 4096)], 4096).unwrap();
        a[30] ^= 1;
        b[30] ^= 1;
        assert_eq!(read(&a, &b), Err(()));
        assert_eq!(read(&a, &[0; 4096]), Ok(None));
        assert_eq!(read(&[0; 4096], &[0; 4096]), Ok(None));
    }

    #[test]
    fn only_whole_blocks_inside_the_region_are_zeroable() {
        let size = 1 << 20;
        assert!(zeroable(file(8192, 4096), 4096, size));
        assert!(!zeroable(file(4096, 4096), 4096, size), "the table's own");
        assert!(!zeroable(file(8193, 4096), 4096, size));
        assert!(!zeroable(file(8192, 100), 4096, size));
        assert!(!zeroable(file(8192, 0), 4096, size));
        assert!(
            !zeroable(file(size, 4096), 4096, size),
            "past the probed end"
        );
        assert!(!zeroable(file(u64::MAX - 4095, 4096), 4096, u64::MAX));
    }
}
