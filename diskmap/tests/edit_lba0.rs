//! Sectors a write-back covers beyond what the table's copies held when it
//! was read (review rc290): the primary's, for a table read from the backup,
//! taken only when asked (`Allow::repair`), since `mkswap` may have put its
//! header there; LBA 0, given a protective MBR only when every byte of it is
//! zero; and a hybrid MBR's other entries, kept true by refusing any edit
//! over the sectors they cover.

mod common;

use common::foreign::mbr_with;
use common::*;
use diskmap::{
    Allow, EditError, Editor, Extent, KAI_CACHE_TYPE, KAI_DATA_TYPE, Place, entry_sectors,
    last_usable_in, read,
};

const SIZES: [usize; 2] = [512, 4096];

/// `disk` after `mkswap` without `-f`: finding a partition table, it keeps
/// the first 1024 bytes, then writes a `page` from byte 1024 on: its header
/// (version 1, the last page, a UUID) and `SWAPSPACE2` in the page's last
/// 10 bytes. With 4 KiB pages on 512-byte sectors that is LBA 2 to 7, the
/// start of the primary's array; with 64 KiB pages on 4Kn, LBA 1 to 15.
fn mkswapped(disk: &Sparse, page: usize) -> Sparse {
    let n = (page / disk.sector) as u64;
    let mut bytes = disk.run(0, n);
    bytes[1024..].fill(0);
    bytes[1024..1028].copy_from_slice(&1u32.to_le_bytes());
    let pages = (disk.sectors * disk.sector as u64 / page as u64 - 1) as u32;
    bytes[1028..1032].copy_from_slice(&pages.to_le_bytes());
    bytes[1036..1052].fill(0x5E);
    bytes[page - 10..].copy_from_slice(b"SWAPSPACE2");
    let mut out = disk.clone();
    out.put(&[(0, bytes)]);
    out
}

/// A GPT disk `mkswap` was run over: the protective MBR and the primary
/// header kept, the primary's array spoiled, the backup whole at the end.
/// The table reads from the backup, and LBA 0 says the disk is GPT's, but a
/// write puts the primary back over the swap header (review rc290, MEDIUM):
/// refused unless asked, whatever else is allowed; asked, the table is
/// written back whole.
#[test]
fn a_repair_from_the_backup_is_made_only_when_asked() {
    for (sector, page) in [(512, 4096), (4096, 65536)] {
        let m = mib(sector);
        let es = entry_sectors(sector);
        let lu = last_usable_in(sector, 64 * m);
        let disk = made(
            sector,
            64 * m,
            &[
                (KAI_DATA_TYPE, g(1), m, 32 * m - 1, "data"),
                (KAI_CACHE_TYPE, g(2), 32 * m, lu, "cache"),
            ],
        );
        let swap = mkswapped(&disk, page);
        assert_eq!(swap.sector_at(0)[..512], disk.sector_at(0)[..512]);
        let table = read(&mut swap.clone()).unwrap();
        assert!(table.from_backup, "the primary's array is the swap header");
        let lba0 = mbr(&swap);
        let n = swap.sectors;
        assert_eq!(
            Editor::new(table.clone(), &lba0, sector, n),
            Err(EditError::FromBackup)
        );
        let grown = Editor::allowing(table.clone(), &lba0, sector, n, GROWN);
        assert_eq!(grown, Err(EditError::FromBackup));
        // Asked: the primary goes back over the swap header.
        let mut ed = Editor::allowing(table, &lba0, sector, n, REPAIR).unwrap();
        let last = n - 1;
        let lbas: Vec<u64> = ed.write().unwrap().iter().map(|(lba, _)| *lba).collect();
        assert_eq!(lbas, [1, 2, last - es, last]);
        let out = written(&swap, &ed);
        assert_eq!(
            out.run(1, 1 + es),
            disk.run(1, 1 + es),
            "the primary as it was"
        );
        ed.delete(g(2)).unwrap();
        let back = check_both(&written(&out, &ed));
        assert_eq!(back.partitions.len(), 1);
        // With both allowed, the same.
        let all = Allow {
            grown: true,
            repair: true,
        };
        let table = read(&mut swap.clone()).unwrap();
        assert!(Editor::allowing(table, &lba0, sector, n, all).is_ok());
    }
}

/// A protective MBR is written only over an LBA 0 that is all zeros, all of
/// its sector (review rc290, LOW 1). A Sun label (0xDABE at byte 508, no
/// 0x55AA), or on 4Kn a sector whose first 512 bytes are zero but whose rest
/// is not, is something else's and is refused, not written over.
#[test]
fn a_protective_mbr_goes_only_over_zeros() {
    for sector in SIZES {
        let m = mib(sector);
        let sectors = 32 * m;
        let disk = made(sector, sectors, &[(KAI_DATA_TYPE, g(1), m, 2 * m - 1, "d")]);
        let mut sun = vec![0u8; sector];
        sun[508..510].copy_from_slice(&[0xDA, 0xBE]);
        let mut lba0s = vec![("a Sun label", sun)];
        if sector > 512 {
            let mut past = vec![0u8; sector];
            past[512..521].copy_from_slice(b"SOMETHING");
            lba0s.push(("bytes past the first 512", past));
            let mut last = vec![0u8; sector];
            last[sector - 1] = 1;
            lba0s.push(("the sector's last byte", last));
        }
        for (what, lba0) in lba0s {
            let mut other = disk.clone();
            other.put(&[(0, lba0)]);
            let table = read(&mut other.clone()).unwrap();
            assert!(!table.from_backup);
            for allow in [Allow::default(), GROWN, REPAIR] {
                let ed = Editor::allowing(table.clone(), &mbr(&other), sector, sectors, allow);
                assert_eq!(ed, Err(EditError::ForeignMbr), "{what}");
            }
        }
        // All zeros: a protective MBR is written (`written` checks it).
        let mut zeros = disk.clone();
        zeros.put(&[(0, vec![0; sector])]);
        let ed = editor(&zeros);
        assert_eq!(ed.write().unwrap()[0].0, 0);
        assert_eq!(written(&zeros, &ed).sector_at(0), disk.sector_at(0));
        // LBA 0 is given whole: 512 bytes of a 4Kn disk's are not it.
        let table = read(&mut zeros.clone()).unwrap();
        let short = Editor::new(table, &[0; 512], sector, sectors);
        let want = match sector {
            512 => Ok(()),
            _ => Err(EditError::SectorSize),
        };
        assert_eq!(short.map(drop), want);
    }
}

/// A hybrid MBR, as gdisk makes one: 0xEE from LBA 1, a FAT entry (0x0C)
/// over the first partition, and a Linux (0x83) and an NTFS (0x07) entry
/// over free space. It is kept as it is, so no edit touches the sectors its
/// other entries cover (review rc290, LOW 2): neither a delete or grow of
/// the partition under the FAT entry, nor an add or grow into the others'
/// sectors, at the first, inside or at the last. An edit up to the sector
/// before them, or from the one after, is taken.
#[test]
fn a_hybrid_mbr_s_other_entries_stay_true() {
    for sector in SIZES {
        let m = mib(sector);
        let sectors = 32 * m;
        let lu = last_usable_in(sector, sectors);
        let mut disk = made(
            sector,
            sectors,
            &[
                (KAI_DATA_TYPE, g(1), m, 2 * m - 1, "fat"),
                (KAI_CACHE_TYPE, g(2), 4 * m, 5 * m - 1, "next"),
            ],
        );
        // The Linux entry covers 8 MiB to the sector before 24 MiB, and the
        // NTFS one 26 MiB to the first sector of 28 MiB, so an add can start
        // on its last.
        let at = |lba: u64| u32::try_from(lba).unwrap();
        let hybrid = [
            (0xEE, 1, at(m - 1)),
            (0x0C, at(m), at(m)),
            (0x83, at(8 * m), at(16 * m)),
            (0x07, at(26 * m), at(2 * m + 1)),
        ];
        disk.put(&[(0, mbr_with(sector, &hybrid))]);
        let mut ed = editor(&disk);
        let n = units("n");
        let into = |first, last| Place::In(Extent { first, last });
        type Edit<'a> = &'a dyn Fn(&mut Editor) -> Result<(), EditError>;
        let refusals: [(&str, Edit); 9] = [
            ("delete under FAT", &|e| e.delete(g(1)).map(drop)),
            ("grow under FAT", &|e| e.grow(g(1), None).map(drop)),
            ("same size", &|e| e.grow(g(1), Some(m)).map(drop)),
            ("grow onto its first", &|e| {
                e.grow(g(2), Some(4 * m + 1)).map(drop)
            }),
            ("grow to the end", &|e| e.grow(g(2), None).map(drop)),
            ("add onto its first", &|e| {
                e.add(part(g(3), &n, into(7 * m, 8 * m), None)).map(drop)
            }),
            ("add inside", &|e| {
                e.add(part(g(3), &n, into(10 * m, 10 * m), None)).map(drop)
            }),
            ("add onto its last", &|e| {
                e.add(part(g(3), &n, into(23 * m, 25 * m), None)).map(drop)
            }),
            ("add from NTFS's last", &|e| {
                e.add(part(g(3), &n, into(28 * m, 29 * m), None)).map(drop)
            }),
        ];
        for (what, edit) in refusals {
            assert_eq!(refused(&mut ed, edit), EditError::Hybrid, "{what}");
        }
        // Up to the sector before the Linux entry, and from the one after.
        assert_eq!(ed.grow(g(2), Some(4 * m)).unwrap().last, 8 * m - 1);
        let p = ed.add(part(g(3), &n, into(24 * m, lu), Some(m))).unwrap();
        assert_eq!((p.first, p.last), (24 * m, 25 * m - 1));
        // The largest free extent is now the Linux entry's sectors.
        assert_eq!(
            ed.free()[1],
            Extent {
                first: 8 * m,
                last: 24 * m - 1
            }
        );
        let why = refused(&mut ed, |e| {
            e.add(part(g(4), &n, Place::Largest, Some(m))).map(drop)
        });
        assert_eq!(why, EditError::Hybrid);
        assert!(ed.delete(g(2)).is_ok());
        // LBA 0 is left as it is (`written` checks), its entries with it.
        let out = written(&disk, &ed);
        assert_eq!(out.sector_at(0), disk.sector_at(0));
        // A protective MBR covers nothing an edit could touch, and nor does
        // an empty entry (type 0, as kaimbr counts it) whatever it names.
        let mut plain = made(sector, sectors, &[(KAI_DATA_TYPE, g(1), m, 2 * m - 1, "p")]);
        let empty = [(0xEE, 1, at(sectors - 1)), (0, at(m), at(m))];
        plain.put(&[(0, mbr_with(sector, &empty))]);
        let mut ed = editor(&plain);
        assert!(ed.grow(g(1), None).is_ok());
        assert!(ed.delete(g(1)).is_ok());
    }
}
