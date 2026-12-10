//! Tables another tool wrote (review r425: the HIGH, MEDIUMs 1, 2 and 4, LOW
//! 2), made by hand in `common/foreign.rs` rather than by diskmap's writer:
//! attribute bits and entry numbers are kept through an edit; only diskmap's
//! own layout is taken (128 entries of 128 bytes at LBA 2), from either
//! copy; and LBA 0 must say the disk is GPT's, or hold nothing but zeros for
//! a table read from the primary (review rc290, LOW 1).

mod common;

use common::foreign::{Entry, Gpt, mbr_with, protective_mbr};
use common::*;
use diskmap::{Allow, EditError, Editor, Guid, Place, Table, read};

const SIZES: [usize; 2] = [512, 4096];

/// Types other systems use, as GPT stores them.
const CHROMEOS_KERNEL: Guid = Guid([
    0x5D, 0x2A, 0x3A, 0xFE, 0x32, 0x4F, 0xA7, 0x41, 0xB7, 0x25, 0xAC, 0xCC, 0x32, 0x85, 0xA3, 0x09,
]);
const LINUX_FS: Guid = Guid([
    0xAF, 0x3D, 0xC6, 0x0F, 0x83, 0x84, 0x72, 0x47, 0x8E, 0x79, 0x3D, 0x69, 0xD8, 0x47, 0x7D, 0xE4,
]);
const WINDOWS_RECOVERY: Guid = Guid([
    0xA4, 0xBB, 0x94, 0xDE, 0xD1, 0x06, 0x40, 0x4D, 0xA1, 0x6A, 0xBF, 0xD5, 0x01, 0x79, 0xD6, 0xAC,
]);
/// A ChromeOS kernel that booted: successful (bit 56), priority 15.
const CROS: u64 = (1 << 56) | (15 << 48);
/// Legacy BIOS bootable.
const LEGACY: u64 = 1 << 2;
/// Windows' recovery partition: no drive letter (bit 63), platform required.
const RECOVERY: u64 = 0x8000_0000_0000_0001;

fn entry(index: u32, kind: Guid, guid: Guid, first: u64, last: u64, attributes: u64) -> Entry {
    Entry {
        index,
        kind,
        guid,
        first,
        last,
        attributes,
        name: "foreign",
    }
}

/// A change made to a hand-made table before it is written.
type Change<'a> = &'a dyn Fn(&mut Gpt);

fn entries(t: &Table) -> Vec<(u32, Guid)> {
    t.partitions.iter().map(|p| (p.index, p.guid)).collect()
}

/// The entry at `index` of the primary array on `disk`.
fn raw_entry(disk: &Sparse, index: u64) -> Vec<u8> {
    let at = index * 128;
    let bytes = disk.run(2 + at / disk.sector as u64, 1);
    let off = (at % disk.sector as u64) as usize;
    bytes[off..off + 128].to_vec()
}

#[test]
fn attribute_bits_are_kept() {
    for sector in SIZES {
        let m = mib(sector);
        let sectors = 64 * m;
        let mut gpt = Gpt::standard(sector, sectors);
        gpt.parts = vec![
            entry(0, CHROMEOS_KERNEL, g(1), m, 2 * m - 1, CROS),
            entry(1, LINUX_FS, g(2), 2 * m, 10 * m - 1, LEGACY),
            entry(2, WINDOWS_RECOVERY, g(3), 10 * m, 11 * m - 1, RECOVERY),
        ];
        let disk = gpt.disk(sectors, protective_mbr(sector, sectors));
        let mut ed = editor(&disk);
        let attrs = |t: &Table| -> Vec<u64> { t.partitions.iter().map(|p| p.attributes).collect() };
        assert_eq!(attrs(ed.table()), [CROS, LEGACY, RECOVERY]);
        // Unedited, the write is the other tool's disk byte for byte.
        assert_eq!(written(&disk, &ed), disk);
        // A grow keeps its partition's; an add gets none.
        assert_eq!(ed.grow(g(3), Some(2 * m)).unwrap().attributes, RECOVERY);
        let n = units("new");
        let p = ed.add(part(g(4), &n, Place::Largest, Some(m))).unwrap();
        assert_eq!((p.index, p.attributes), (3, 0));
        let disk = written(&disk, &ed);
        assert_eq!(attrs(&check_both(&disk)), [CROS, LEGACY, RECOVERY, 0]);
        for (i, want) in [CROS, LEGACY, RECOVERY, 0].into_iter().enumerate() {
            assert_eq!(raw_entry(&disk, i as u64)[48..56], want.to_le_bytes());
        }
    }
}

/// Entries 0, 1 and 4 used: each keeps its number, a new partition takes the
/// lowest free entry, and a delete leaves a hole.
#[test]
fn entry_numbers_are_kept() {
    for sector in SIZES {
        let m = mib(sector);
        let sectors = 64 * m;
        let mut gpt = Gpt::standard(sector, sectors);
        gpt.parts = vec![
            entry(0, LINUX_FS, g(1), m, 2 * m - 1, 0),
            entry(1, LINUX_FS, g(2), 2 * m, 3 * m - 1, 0),
            entry(4, LINUX_FS, g(5), 5 * m, 6 * m - 1, 0),
        ];
        let disk = gpt.disk(sectors, protective_mbr(sector, sectors));
        let mut ed = editor(&disk);
        assert_eq!(entries(ed.table()), [(0, g(1)), (1, g(2)), (4, g(5))]);
        assert_eq!(written(&disk, &ed), disk);
        let n = units("n");
        for (guid, want) in [(g(10), 2), (g(11), 3), (g(12), 5)] {
            let p = ed.add(part(guid, &n, Place::Largest, Some(m))).unwrap();
            assert_eq!(p.index, want, "{guid:?}");
        }
        assert_eq!(ed.delete(g(2)).unwrap().index, 1);
        let disk = written(&disk, &ed);
        let back = check_both(&disk);
        let numbers: Vec<u32> = back.partitions.iter().map(|p| p.index).collect();
        assert_eq!(numbers, [0, 2, 3, 4, 5]);
        assert!(raw_entry(&disk, 1).iter().all(|&b| b == 0), "a hole");
        assert_eq!(raw_entry(&disk, 4)[16..32], g(5).0, "entry 4 stays");
        let p = ed.add(part(g(13), &n, Place::Largest, Some(m))).unwrap();
        assert_eq!(p.index, 1);
        let back = check_both(&written(&disk, &ed));
        assert_eq!(entries(&back)[..2], [(0, g(1)), (1, g(13))]);
    }
}

/// Valid GPTs laid out as diskmap's is not: each reads, and none is edited,
/// since diskmap's arrays would land on sectors theirs never covered. With
/// the primary gone, the backup alone is refused the same way, whatever is
/// allowed (review rc290, LOW 3).
#[test]
fn only_diskmap_s_layout_is_edited() {
    let m = mib(512);
    let sectors = 64 * m;
    let parts = vec![
        entry(0, LINUX_FS, g(1), 2 * m, 3 * m - 1, 0),
        entry(1, LINUX_FS, g(2), 3 * m, 4 * m - 1, 0),
    ];
    let with = |sector: usize, f: Change| {
        let sectors = sectors * 512 / sector as u64;
        let mut gpt = Gpt::standard(sector, sectors);
        gpt.parts = parts.clone();
        f(&mut gpt);
        gpt.disk(sectors, protective_mbr(sector, sectors))
    };
    // An array of `n` entries of 128 bytes at LBA 2, and its usable range.
    let entries = |n: u32| {
        move |t: &mut Gpt| {
            let len = (n * 128).div_ceil(t.sector as u32) as u64;
            t.entries = n;
            t.first_usable = 2 + len;
            t.last_usable = t.backup_at - 1 - len;
        }
    };
    // The last case's backup is not at the last LBA, so it is not read alone.
    let cases: [(&str, usize, Change); 7] = [
        ("56 entries (sunxi: its SPL at 8 KiB)", 512, &entries(56)),
        ("16 entries", 512, &entries(16)),
        ("4Kn, 32 entries", 4096, &entries(32)),
        ("the array moved to 2048 (sgdisk -j)", 512, &|t| {
            t.array_at = 2048;
            t.first_usable = 2048 + 32;
        }),
        ("first usable at 1 MiB", 512, &|t| t.first_usable = m),
        ("64 entries of 256 bytes", 512, &|t| {
            (t.entries, t.entry_bytes) = (64, 256);
        }),
        ("an AlternateLBA short of the end", 512, &|t| {
            t.backup_at -= 1
        }),
    ];
    let all = Allow {
        grown: true,
        repair: true,
    };
    for (i, (what, sector, f)) in cases.into_iter().enumerate() {
        let disk = with(sector, f);
        let mut only = disk.clone();
        only.data.insert(1, vec![0; sector]);
        let copies = match i {
            6 => vec![disk],
            _ => vec![disk, only],
        };
        for (backup, disk) in copies.iter().enumerate() {
            let table = read(&mut disk.clone()).unwrap_or_else(|e| panic!("{what}: {e:?}"));
            assert_eq!(table.from_backup, backup == 1, "{what}");
            let ed = Editor::new(table.clone(), &mbr(disk), sector, disk.sectors);
            assert_eq!(ed, Err(EditError::Layout), "{what}");
            for allow in [GROWN, REPAIR, all] {
                let ed = Editor::allowing(table.clone(), &mbr(disk), sector, disk.sectors, allow);
                assert_eq!(ed, Err(EditError::Layout), "{what}, {allow:?}");
            }
        }
    }
    // The same partitions laid out as diskmap's are edited.
    let disk = with(512, &|_| {});
    let table = read(&mut disk.clone()).unwrap();
    assert!(Editor::new(table, &mbr(&disk), 512, sectors).is_ok());
}

/// LBA 0 decides whether the disk is GPT's to write.
#[test]
fn lba_0_says_whose_disk_it_is() {
    for sector in SIZES {
        let m = mib(sector);
        let sectors = 32 * m;
        let mut gpt = Gpt::standard(sector, sectors);
        gpt.parts = vec![entry(0, LINUX_FS, g(1), m, 2 * m - 1, 0)];
        // `Editor::new`, which a grown disk allowed changes nothing for here.
        let take = |disk: &Sparse| {
            let table = read(&mut disk.clone()).expect("a GPT reads");
            let ed = Editor::new(table.clone(), &mbr(disk), sector, sectors);
            let grown = Editor::allowing(table, &mbr(disk), sector, sectors, GROWN);
            assert_eq!(ed, grown);
            ed
        };
        // With a repair from the backup allowed.
        let repair = |disk: &Sparse| {
            let table = read(&mut disk.clone()).expect("a GPT reads");
            Editor::allowing(table, &mbr(disk), sector, sectors, REPAIR)
        };
        let big = u32::try_from(sectors - 2048).unwrap();
        // A whole-disk LVM physical volume: LBA 0 zero, its label at 1 and
        // its metadata after, over the primary, and an old GPT's backup left
        // at the end. A write would cover the label.
        let mut lvm = Sparse::new(sector, sectors);
        let mut label = vec![0x5A; sector];
        label[..8].copy_from_slice(b"LABELONE");
        lvm.put(&[(1, label), (2, vec![0xC3; 8 * sector])]);
        gpt.put_backup(&mut lvm);
        assert!(read(&mut lvm.clone()).unwrap().from_backup);
        assert_eq!(take(&lvm), Err(EditError::BackupOnly));
        assert_eq!(repair(&lvm), Err(EditError::BackupOnly), "even asked");
        // The same with a legacy MBR at LBA 0, or with garbage and no 0x55AA.
        let mut legacy = lvm.clone();
        legacy.put(&[(0, mbr_with(sector, &[(0x8E, 2048, big)]))]);
        assert_eq!(take(&legacy), Err(EditError::ForeignMbr));
        assert_eq!(repair(&legacy), Err(EditError::ForeignMbr));
        let mut junk = lvm.clone();
        junk.put(&[(0, vec![0x4C; sector])]);
        assert_eq!(take(&junk), Err(EditError::BackupOnly));
        assert_eq!(repair(&junk), Err(EditError::BackupOnly));
        // An MBR disk (0x83, no 0xEE) with an old GPT whole on it.
        let old = gpt.disk(sectors, mbr_with(sector, &[(0x83, 2048, big)]));
        assert!(!read(&mut old.clone()).unwrap().from_backup);
        assert_eq!(take(&old), Err(EditError::ForeignMbr));
        // 0xEE entries not where GPT's goes: elsewhere, empty, or one of two.
        for odd in [
            vec![(0xEE, 2048, big)],
            vec![(0xEE, 1, 0)],
            vec![(0xEE, 1, 2047), (0xEE, 2048, big)],
        ] {
            let disk = gpt.disk(sectors, mbr_with(sector, &odd));
            assert_eq!(take(&disk), Err(EditError::ForeignMbr), "{odd:?}");
        }
        // A hybrid MBR is GPT's, and is left as it is (`written` checks).
        let hybrid = mbr_with(sector, &[(0xEE, 1, 2047), (0x0C, 2048, 2048)]);
        let disk = gpt.disk(sectors, hybrid);
        let mut ed = take(&disk).unwrap();
        let n = units("h");
        ed.add(part(g(2), &n, Place::Largest, Some(m))).unwrap();
        written(&disk, &ed);
        // No MBR, with the primary whole: a protective MBR is written first.
        let disk = gpt.disk(sectors, vec![0; sector]);
        let ed = take(&disk).unwrap();
        assert_eq!(ed.write().unwrap()[0].0, 0);
        let out = written(&disk, &ed);
        assert!(protective(&out.sector_at(0), sectors));
        // ... and is then left alone.
        assert_eq!(editor(&out).write().unwrap()[0].0, 1);
        // No 0x55AA but not zeros: something else's, not written over
        // (review rc290, LOW 1; `edit_lba0.rs` has more).
        let junk = gpt.disk(sectors, vec![0x4C; sector]);
        assert_eq!(take(&junk), Err(EditError::ForeignMbr));
        assert_eq!(repair(&junk), Err(EditError::ForeignMbr));
        // A protective MBR and only the backup: the primary is rewritten, but
        // only when asked (review rc290, MEDIUM).
        let mut backup = Sparse::new(sector, sectors);
        backup.put(&[(0, protective_mbr(sector, sectors))]);
        gpt.put_backup(&mut backup);
        assert_eq!(take(&backup), Err(EditError::FromBackup));
        let ed = repair(&backup).unwrap();
        assert!(ed.table().from_backup);
        let back = check_both(&written(&backup, &ed));
        assert_eq!(entries(&back), [(0, g(1))]);
    }
}

/// A `Table` built with its partitions out of entry order is taken in entry
/// order, so the lowest free entry is the one a new partition gets (review
/// rc290, LOW 3: without that, it would share entry 0).
#[test]
fn partitions_out_of_entry_order_are_taken_in_order() {
    for sector in SIZES {
        let m = mib(sector);
        let sectors = 32 * m;
        let mut gpt = Gpt::standard(sector, sectors);
        gpt.parts = vec![
            entry(0, LINUX_FS, g(1), m, 2 * m - 1, 0),
            entry(2, LINUX_FS, g(3), 3 * m, 4 * m - 1, 0),
            entry(3, LINUX_FS, g(4), 4 * m, 5 * m - 1, 0),
        ];
        let disk = gpt.disk(sectors, protective_mbr(sector, sectors));
        let mut table = read(&mut disk.clone()).unwrap();
        table.partitions.reverse();
        let mut ed = Editor::new(table, &mbr(&disk), sector, sectors).unwrap();
        assert_eq!(entries(ed.table()), [(0, g(1)), (2, g(3)), (3, g(4))]);
        let n = units("n");
        let p = ed.add(part(g(2), &n, Place::Largest, Some(m))).unwrap();
        assert_eq!(p.index, 1);
        let p = ed.add(part(g(5), &n, Place::Largest, Some(m))).unwrap();
        assert_eq!(p.index, 4);
        let back = check_both(&written(&disk, &ed));
        let want = [(0, g(1)), (1, g(2)), (2, g(3)), (3, g(4)), (4, g(5))];
        assert_eq!(entries(&back), want);
    }
}
