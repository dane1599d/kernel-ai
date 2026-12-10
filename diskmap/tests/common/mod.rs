//! The editor's tests' disks and checks: a sparse disk of 512-byte or 4 KiB
//! sectors, and what every written table goes through. It is read back by
//! diskmap's own reader from the primary and again from the backup alone, and
//! both headers (signature, LBAs, CRCs) and both arrays are checked byte by
//! byte.
#![allow(dead_code)]

pub mod foreign;

use std::collections::BTreeMap;

use diskmap::{
    Add, Allow, Disk, EditError, Editor, Error, Guid, KAI_DATA_TYPE, Place, Spec, Table, crc32,
    entry_sectors, layout_in, read,
};

/// A disk that holds only the sectors written; the others read as zeros.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sparse {
    pub sector: usize,
    pub sectors: u64,
    pub data: BTreeMap<u64, Vec<u8>>,
}

impl Sparse {
    pub fn new(sector: usize, sectors: u64) -> Sparse {
        Sparse {
            sector,
            sectors,
            data: BTreeMap::new(),
        }
    }

    /// Writes whole sectors, each inside the disk, as a device would.
    pub fn put(&mut self, writes: &[(u64, Vec<u8>)]) {
        for (lba, bytes) in writes {
            assert!(bytes.len().is_multiple_of(self.sector), "part of a sector");
            for (i, s) in bytes.chunks(self.sector).enumerate() {
                let at = lba + i as u64;
                assert!(at < self.sectors, "a write past the disk");
                self.data.insert(at, s.to_vec());
            }
        }
    }

    pub fn sector_at(&self, lba: u64) -> Vec<u8> {
        self.data
            .get(&lba)
            .cloned()
            .unwrap_or_else(|| vec![0; self.sector])
    }

    pub fn run(&self, lba: u64, n: u64) -> Vec<u8> {
        (lba..lba + n).flat_map(|at| self.sector_at(at)).collect()
    }
}

impl Disk for Sparse {
    fn sectors(&self) -> u64 {
        self.sectors
    }
    fn read(&mut self, lba: u64, out: &mut [u8]) -> Result<(), Error> {
        assert!(out.len().is_multiple_of(self.sector), "part of a sector");
        let n = (out.len() / self.sector) as u64;
        if lba.checked_add(n).is_none_or(|end| end > self.sectors) {
            return Err(Error::Read);
        }
        for (i, chunk) in out.chunks_mut(self.sector).enumerate() {
            chunk.copy_from_slice(&self.sector_at(lba + i as u64));
        }
        Ok(())
    }
    fn sector_size(&self) -> usize {
        self.sector
    }
}

/// The disk's GUID in every test.
pub const DISK: Guid = Guid([0x11; 16]);

/// A unique GUID: never zero, a type or [`DISK`].
pub fn g(n: u32) -> Guid {
    let mut b = [0xA5; 16];
    b[..4].copy_from_slice(&n.to_le_bytes());
    Guid(b)
}

/// LBAs in 1 MiB.
pub fn mib(sector: usize) -> u64 {
    (1 << 20) / sector as u64
}

pub fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// A disk laid out by diskmap's writer, LBA 0 included: (type, GUID, first,
/// last, name) per partition, in entries from 0.
pub fn made(sector: usize, sectors: u64, parts: &[(Guid, Guid, u64, u64, &str)]) -> Sparse {
    let specs: Vec<Spec> = (0..)
        .zip(parts)
        .map(|(index, &(kind, guid, first, last, name))| Spec {
            index,
            kind,
            guid,
            first,
            last,
            attributes: 0,
            name,
        })
        .collect();
    let mut disk = Sparse::new(sector, sectors);
    disk.put(&layout_in(sector, sectors, DISK, &specs).unwrap());
    disk
}

/// `disk`'s LBA 0, all of its sector: what an editor is given. The MBR is
/// its first 512 bytes.
pub fn mbr(disk: &Sparse) -> Vec<u8> {
    disk.sector_at(0)
}

/// What an editor is let take beyond a table written back as it is: a disk
/// grown since its table was written, or a table read from the backup.
pub const GROWN: Allow = Allow {
    grown: true,
    repair: false,
};
pub const REPAIR: Allow = Allow {
    grown: false,
    repair: true,
};

/// An editor of the table diskmap reads from `disk`.
pub fn editor(disk: &Sparse) -> Editor {
    let table = read(&mut disk.clone()).expect("the disk reads");
    Editor::new(table, &mbr(disk), disk.sector, disk.sectors).expect("the table is editable")
}

/// Whether `s` is the protective MBR diskmap writes on a disk of `sectors`:
/// one 0xEE entry from LBA 1 over the rest of the disk (or as much as 32
/// bits count), the signature, and nothing else.
pub fn protective(s: &[u8], sectors: u64) -> bool {
    let mut want = vec![0u8; s.len()];
    want[446 + 1..446 + 4].copy_from_slice(&[0, 2, 0]);
    want[446 + 4] = 0xEE;
    want[446 + 5..446 + 8].copy_from_slice(&[0xFF; 3]);
    want[446 + 8..446 + 12].copy_from_slice(&1u32.to_le_bytes());
    let size = u32::try_from(sectors - 1).unwrap_or(u32::MAX);
    want[446 + 12..446 + 16].copy_from_slice(&size.to_le_bytes());
    want[510..512].copy_from_slice(&[0x55, 0xAA]);
    s == want
}

/// A kai-data partition to add.
pub fn part(guid: Guid, name: &[u16], place: Place, sectors: Option<u64>) -> Add<'_> {
    Add {
        kind: KAI_DATA_TYPE,
        guid,
        name,
        place,
        sectors,
    }
}

/// `disk` with what `ed` writes written, which must read back, from either
/// copy, as the table `ed` holds. An MBR at LBA 0 is left alone; over an LBA
/// 0 of zeros, a protective MBR is written first.
pub fn written(disk: &Sparse, ed: &Editor) -> Sparse {
    let writes = ed.write().expect("an edited table writes");
    let zeros = disk.sector_at(0).iter().all(|&b| b == 0);
    let mut out = disk.clone();
    out.put(&writes);
    if !zeros {
        assert!(
            writes.iter().all(|(lba, _)| *lba != 0),
            "LBA 0 is left alone"
        );
        assert_eq!(out.sector_at(0), disk.sector_at(0));
    } else {
        assert_eq!(writes[0].0, 0, "a protective MBR first");
        assert!(writes[1..].iter().all(|(lba, _)| *lba != 0));
        assert!(protective(&out.sector_at(0), disk.sectors));
    }
    let table = check_both(&out);
    let want = ed.table();
    assert_eq!(table.partitions, want.partitions, "read back as edited");
    assert_eq!(table.disk_guid, want.disk_guid);
    out
}

/// Both copies of the table on `disk`: each header's fields and CRC, each
/// array's CRC, the arrays the same bytes, and each copy read alone by
/// diskmap's reader to the same table. Returns the primary's.
pub fn check_both(disk: &Sparse) -> Table {
    let last = disk.sectors - 1;
    let es = entry_sectors(disk.sector);
    let primary = disk.sector_at(1);
    let backup = disk.sector_at(last);
    let header = |h: &[u8], mine: u64, other: u64, array_at: u64| {
        let word = |i: usize| u32::from_le_bytes(h[i..i + 4].try_into().unwrap());
        let long = |i: usize| u64::from_le_bytes(h[i..i + 8].try_into().unwrap());
        assert_eq!(&h[..8], b"EFI PART");
        assert_eq!((word(8), word(12)), (0x0001_0000, 92));
        let mut copy = h[..92].to_vec();
        copy[16..20].fill(0);
        assert_eq!(crc32(&copy), word(16), "the header's CRC");
        assert_eq!((long(24), long(32), long(72)), (mine, other, array_at));
        assert_eq!((word(80), word(84)), (128, 128));
        assert!(h[92..].iter().all(|&b| b == 0), "the rest of the sector");
        let array = disk.run(array_at, es);
        assert_eq!(crc32(&array), word(88), "the array's CRC");
        array
    };
    let a = header(&primary, 1, last, 2);
    let b = header(&backup, last, 1, last - es);
    assert_eq!(a, b, "the backup array is the primary's");
    assert_eq!(
        primary[40..72],
        backup[40..72],
        "usable range and disk GUID"
    );
    let table = read(&mut disk.clone()).expect("the primary reads");
    assert!(!table.from_backup);
    assert!(table.backup_ok, "the backup holds the same table");
    assert_eq!((table.alternate, table.entries_at), (last, 2));
    assert_eq!((table.entries, table.entry_bytes), (128, 128));
    let mut only = disk.clone();
    only.data.insert(1, vec![0; disk.sector]);
    let other = read(&mut only).expect("the backup reads alone");
    assert!(other.from_backup);
    assert_eq!(
        other,
        Table {
            from_backup: true,
            alternate: 1,
            entries_at: last - es,
            ..table.clone()
        }
    );
    table
}

/// Runs an edit that must be refused, and checks it changed nothing: the
/// editor, and the bytes it writes. Returns why it was refused.
pub fn refused(
    ed: &mut Editor,
    edit: impl FnOnce(&mut Editor) -> Result<(), EditError>,
) -> EditError {
    let before = ed.clone();
    let bytes = ed.write().expect("the table writes");
    let why = edit(ed).expect_err("the edit is refused");
    assert_eq!(*ed, before, "a refused edit ({why:?}) changed the table");
    assert_eq!(
        ed.write().unwrap(),
        bytes,
        "a refused edit changed the bytes"
    );
    why
}
