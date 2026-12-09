//! GPTs written by hand, not by diskmap's writer: what another tool leaves,
//! or what is left of a GPT on a disk that has since become something else.
//! Every field is the caller's, so a table can be laid out as no diskmap
//! table is, and the bytes are UEFI's (§5.3.2), not the writer's own.

use diskmap::{Guid, crc32};

use super::{DISK, Sparse};

/// One entry of the array.
#[derive(Clone, Debug)]
pub struct Entry {
    pub index: u32,
    pub kind: Guid,
    pub guid: Guid,
    pub first: u64,
    pub last: u64,
    pub attributes: u64,
    pub name: &'static str,
}

/// A table's layout and its entries.
#[derive(Clone, Debug)]
pub struct Gpt {
    pub sector: usize,
    pub disk: Guid,
    /// Entries in the array, and bytes in each.
    pub entries: u32,
    pub entry_bytes: u32,
    /// The primary's array; the backup's ends just before its header.
    pub array_at: u64,
    pub first_usable: u64,
    pub last_usable: u64,
    /// The backup header, which the primary names as its other copy.
    pub backup_at: u64,
    pub parts: Vec<Entry>,
}

impl Gpt {
    /// diskmap's own layout on a disk of `sectors`, with no entries yet.
    pub fn standard(sector: usize, sectors: u64) -> Gpt {
        let es = 128 * 128 / sector as u64;
        Gpt {
            sector,
            disk: DISK,
            entries: 128,
            entry_bytes: 128,
            array_at: 2,
            first_usable: 2 + es,
            last_usable: sectors - 2 - es,
            backup_at: sectors - 1,
            parts: Vec::new(),
        }
    }

    /// The array in whole sectors, and the CRC of its entries' bytes.
    pub fn array(&self) -> (Vec<u8>, u32) {
        let len = (self.entries * self.entry_bytes) as usize;
        let mut a = vec![0u8; len.next_multiple_of(self.sector)];
        for p in &self.parts {
            let e = &mut a[p.index as usize * self.entry_bytes as usize..];
            e[..16].copy_from_slice(&p.kind.0);
            e[16..32].copy_from_slice(&p.guid.0);
            e[32..40].copy_from_slice(&p.first.to_le_bytes());
            e[40..48].copy_from_slice(&p.last.to_le_bytes());
            e[48..56].copy_from_slice(&p.attributes.to_le_bytes());
            for (j, u) in p.name.encode_utf16().enumerate() {
                e[56 + 2 * j..58 + 2 * j].copy_from_slice(&u.to_le_bytes());
            }
        }
        let crc = crc32(&a[..len]);
        (a, crc)
    }

    fn header(&self, mine: u64, other: u64, array_at: u64, crc: u32) -> Vec<u8> {
        let mut h = vec![0u8; self.sector];
        h[..8].copy_from_slice(b"EFI PART");
        h[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        h[12..16].copy_from_slice(&92u32.to_le_bytes());
        h[24..32].copy_from_slice(&mine.to_le_bytes());
        h[32..40].copy_from_slice(&other.to_le_bytes());
        h[40..48].copy_from_slice(&self.first_usable.to_le_bytes());
        h[48..56].copy_from_slice(&self.last_usable.to_le_bytes());
        h[56..72].copy_from_slice(&self.disk.0);
        h[72..80].copy_from_slice(&array_at.to_le_bytes());
        h[80..84].copy_from_slice(&self.entries.to_le_bytes());
        h[84..88].copy_from_slice(&self.entry_bytes.to_le_bytes());
        h[88..92].copy_from_slice(&crc.to_le_bytes());
        let hcrc = crc32(&h[..92]);
        h[16..20].copy_from_slice(&hcrc.to_le_bytes());
        h
    }

    /// The primary's header at LBA 1 and its array.
    pub fn put_primary(&self, disk: &mut Sparse) {
        let (array, crc) = self.array();
        let header = self.header(1, self.backup_at, self.array_at, crc);
        disk.put(&[(1, header), (self.array_at, array)]);
    }

    /// The backup's array, then its header.
    pub fn put_backup(&self, disk: &mut Sparse) {
        let (array, crc) = self.array();
        let at = self.backup_at - (array.len() / self.sector) as u64;
        let header = self.header(self.backup_at, 1, at, crc);
        disk.put(&[(at, array), (self.backup_at, header)]);
    }

    /// Both copies on a disk of `sectors` with `lba0` at LBA 0.
    pub fn disk(&self, sectors: u64, lba0: Vec<u8>) -> Sparse {
        let mut disk = Sparse::new(self.sector, sectors);
        disk.put(&[(0, lba0)]);
        self.put_primary(&mut disk);
        self.put_backup(&mut disk);
        disk
    }
}

/// An MBR sector with `entries` as (type, first LBA, sectors), and the
/// 0x55AA signature.
pub fn mbr_with(sector: usize, entries: &[(u8, u32, u32)]) -> Vec<u8> {
    let mut s = vec![0u8; sector];
    for (i, &(kind, first, len)) in entries.iter().enumerate() {
        let e = &mut s[446 + 16 * i..462 + 16 * i];
        e[4] = kind;
        e[8..12].copy_from_slice(&first.to_le_bytes());
        e[12..16].copy_from_slice(&len.to_le_bytes());
    }
    s[510..512].copy_from_slice(&[0x55, 0xAA]);
    s
}

/// A protective MBR of a disk of `sectors`, as UEFI §5.2.3 has it.
pub fn protective_mbr(sector: usize, sectors: u64) -> Vec<u8> {
    let size = u32::try_from(sectors - 1).unwrap_or(u32::MAX);
    mbr_with(sector, &[(0xEE, 1, size)])
}
