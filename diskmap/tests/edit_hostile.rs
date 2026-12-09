//! The editor's hostile cases (P6 queue S9): a gap of exactly 1 MiB, 4 KiB
//! sectors, a partition ending at the last usable LBA, a 37-unit name or a
//! lone surrogate, a full table, a zero type GUID, a duplicate unique GUID, a
//! table read from the backup; and overlaps, sectors outside the usable LBAs
//! and tables the writer cannot rewrite. Each refused edit is checked to
//! change nothing (`common::refused`), and each accepted one is written and
//! read back from both copies (`common::written`).

mod common;

use common::*;
use diskmap::{
    Add, EditError, Editor, Error, Extent, Guid, KAI_CACHE_TYPE, KAI_DATA_TYPE, KAI_R_TYPE,
    Partition, Place, TYPES, Table, entry_sectors, last_usable_in, read,
};

const SIZES: [usize; 2] = [512, 4096];

/// `kai-data`, a gap of `gap` sectors from 2 MiB, then `kai-cache` to the
/// end of a 16 MiB disk.
fn gapped(sector: usize, gap: u64) -> Sparse {
    let m = mib(sector);
    let lu = last_usable_in(sector, 16 * m);
    made(
        sector,
        16 * m,
        &[
            (KAI_DATA_TYPE, g(1), m, 2 * m - 1, "data"),
            (KAI_CACHE_TYPE, g(2), 2 * m + gap, lu, "cache"),
        ],
    )
}

#[test]
fn a_gap_of_exactly_1_mib() {
    for sector in SIZES {
        let m = mib(sector);
        let n = units("r");
        let disk = gapped(sector, m);
        let mut ed = editor(&disk);
        let gap = Extent {
            first: 2 * m,
            last: 3 * m - 1,
        };
        assert_eq!(ed.free(), [gap]);
        assert_eq!(gap.sectors(), m);
        // One sector more than the gap is refused; exactly the gap fits,
        // against both neighbours.
        let more = part(g(3), &n, Place::Largest, Some(m + 1));
        assert_eq!(
            refused(&mut ed, |e| e.add(more).map(|_| ())),
            EditError::NoSpace
        );
        let p = ed.add(part(g(3), &n, Place::In(gap), Some(m))).unwrap();
        assert_eq!((p.first, p.last), (2 * m, 3 * m - 1));
        assert!(ed.free().is_empty());
        let back = check_both(&written(&disk, &ed));
        assert_eq!(back.partitions.len(), 3);
        // A sector short of 1 MiB: listed, and 1 MiB does not fit in it.
        let disk = gapped(sector, m - 1);
        let mut ed = editor(&disk);
        assert_eq!(ed.free()[0].sectors(), m - 1);
        let whole = part(g(3), &n, Place::Largest, Some(m));
        assert_eq!(
            refused(&mut ed, |e| e.add(whole).map(|_| ())),
            EditError::NoSpace
        );
        assert_eq!(
            ed.add(part(g(3), &n, Place::Largest, None))
                .unwrap()
                .sectors(),
            m - 1
        );
        written(&disk, &ed);
        // Exactly 1 MiB, but ten sectors off a boundary: only the ten from
        // the boundary are free to use.
        let lu = last_usable_in(sector, 16 * m);
        let disk = made(
            sector,
            16 * m,
            &[
                (KAI_DATA_TYPE, g(1), m, 2 * m + 9, "data"),
                (KAI_CACHE_TYPE, g(2), 3 * m + 10, lu, "cache"),
            ],
        );
        let mut ed = editor(&disk);
        let off = Extent {
            first: 2 * m + 10,
            last: 3 * m + 9,
        };
        assert_eq!(off.sectors(), m);
        assert_eq!(
            ed.free(),
            [Extent {
                first: 3 * m,
                last: 3 * m + 9
            }]
        );
        let whole = part(g(3), &n, Place::In(off), Some(m));
        assert_eq!(
            refused(&mut ed, |e| e.add(whole).map(|_| ())),
            EditError::NoSpace
        );
        let p = ed.add(part(g(3), &n, Place::In(off), None)).unwrap();
        assert_eq!((p.first, p.last), (3 * m, 3 * m + 9));
        written(&disk, &ed);
    }
}

/// 4 KiB sectors: LBAs and boundaries are the disk's (1 MiB is 256 LBAs),
/// the array is 4 sectors and the backup's starts 5 sectors from the end.
#[test]
fn four_k_sectors() {
    let (sector, m) = (4096, 256);
    let sectors = 32 * m;
    let lu = last_usable_in(sector, sectors);
    assert_eq!((entry_sectors(sector), lu), (4, sectors - 6));
    let disk = made(sector, sectors, &[(KAI_DATA_TYPE, g(1), 6, 99, "early")]);
    let mut ed = editor(&disk);
    assert_eq!(ed.free(), [Extent { first: m, last: lu }]);
    let n = units("k");
    let p = ed.add(part(g(2), &n, Place::Largest, Some(3))).unwrap();
    assert_eq!((p.first, p.last), (256, 258));
    let p = ed.add(part(g(3), &n, Place::Largest, Some(m))).unwrap();
    assert_eq!((p.first, p.last), (512, 767), "the next boundary, not 259");
    let disk = written(&disk, &ed);
    assert_eq!(&disk.sector_at(1)[..8], b"EFI PART");
    assert_eq!(&disk.sector_at(sectors - 1)[..8], b"EFI PART");
    // Grown to the sector before the next, deleted, and the space reused.
    assert_eq!(ed.grow(g(1), None).unwrap().last, 255);
    assert!(ed.delete(g(2)).is_ok());
    let freed = Extent {
        first: 256,
        last: 511,
    };
    assert_eq!(
        ed.free(),
        [
            freed,
            Extent {
                first: 768,
                last: lu
            }
        ]
    );
    let p = ed.add(part(g(4), &n, Place::Largest, None)).unwrap();
    assert_eq!((p.first, p.last), (768, lu));
    let back = check_both(&written(&disk, &ed));
    assert_eq!(back.last_usable, lu);
    // The same table is no 512-byte disk's (whose LBA 0 is this one's first
    // 512 bytes).
    let table = read(&mut disk.clone()).unwrap();
    let why = Editor::new(table, &mbr(&disk)[..512], 512, sectors * 8).unwrap_err();
    assert_eq!(why, EditError::Unwritable(Error::BadLayout));
}

#[test]
fn a_partition_ending_at_the_last_usable_lba() {
    for sector in SIZES {
        let m = mib(sector);
        let sectors = 8 * m;
        let lu = last_usable_in(sector, sectors);
        let disk = made(sector, sectors, &[(KAI_DATA_TYPE, g(1), m, lu, "data")]);
        let mut ed = editor(&disk);
        let len = lu - m + 1;
        assert!(ed.free().is_empty());
        assert_eq!(
            refused(&mut ed, |e| e.grow(g(1), None).map(|_| ())),
            EditError::NoSpace
        );
        let one_more = |e: &mut Editor| e.grow(g(1), Some(len + 1)).map(|_| ());
        assert_eq!(refused(&mut ed, one_more), EditError::OutsideUsable);
        let past = Extent {
            first: lu + 1,
            last: lu + 1,
        };
        let n = units("x");
        let add = part(g(2), &n, Place::In(past), None);
        assert_eq!(
            refused(&mut ed, |e| e.add(add).map(|_| ())),
            EditError::OutsideUsable
        );
        assert_eq!(ed.grow(g(1), Some(len)).unwrap().last, lu);
        assert_eq!(written(&disk, &ed), disk);
        // Deleted and added again, it ends at the last usable LBA, the sector
        // before the backup array.
        assert!(ed.delete(g(1)).is_ok());
        let p = ed.add(part(g(2), &n, Place::Largest, None)).unwrap();
        assert_eq!((p.first, p.last), (m, lu));
        let back = check_both(&written(&disk, &ed));
        assert_eq!(back.partitions[0].last, lu);
        assert_eq!(lu + 1, sectors - 1 - entry_sectors(sector));
    }
}

#[test]
fn a_37_unit_name_or_a_lone_surrogate() {
    let sector = 512;
    let m = mib(sector);
    let disk = made(sector, 16 * m, &[]);
    let mut ed = editor(&disk);
    let clef = "\u{1D11E}"; // two UTF-16 units
    let mut bad: Vec<(Vec<u16>, EditError)> = vec![
        (units(&"a".repeat(37)), EditError::NameTooLong),
        (units(&(clef.repeat(18) + "a")), EditError::NameTooLong),
        (units(&clef.repeat(19)), EditError::NameTooLong),
        (vec![0xD800], EditError::BadName),
        (vec![0xDC00], EditError::BadName),
        (vec![0x61, 0xD834, 0x62], EditError::BadName),
        (vec![0xDD1E, 0xD834], EditError::BadName),
        (vec![0x61, 0, 0x62], EditError::BadName),
    ];
    bad.push((vec![0x61; 1 << 20], EditError::NameTooLong));
    for (name, why) in &bad {
        let add = part(g(1), name, Place::Largest, Some(m));
        assert_eq!(
            refused(&mut ed, |e| e.add(add).map(|_| ())),
            *why,
            "{name:x?}"
        );
    }
    assert_eq!(written(&disk, &ed), disk, "nothing was added");
    // 36 units, in one- and two-unit characters, and an empty name, are kept.
    let good = [
        "b".repeat(36),
        clef.repeat(18),
        clef.repeat(17) + "cd",
        String::new(),
    ];
    for (i, name) in good.iter().enumerate() {
        let n = units(name);
        ed.add(part(g(10 + i as u32), &n, Place::Largest, Some(m)))
            .unwrap();
    }
    let back = check_both(&written(&disk, &ed));
    let names: Vec<&str> = back.partitions.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, good.iter().map(String::as_str).collect::<Vec<_>>());
}

#[test]
fn adding_to_a_full_table() {
    for sector in SIZES {
        let m = mib(sector);
        let disk = made(sector, 160 * m, &[]);
        let mut ed = editor(&disk);
        for i in 0..128 {
            let n = units(&format!("p{i}"));
            ed.add(part(g(i + 1), &n, Place::Largest, Some(m))).unwrap();
        }
        assert!(!ed.free().is_empty(), "free space, but no free entry");
        let n = units("p128");
        let add = part(g(500), &n, Place::Largest, Some(m));
        assert_eq!(
            refused(&mut ed, |e| e.add(add).map(|_| ())),
            EditError::Full
        );
        let disk = written(&disk, &ed);
        assert_eq!(check_both(&disk).partitions.len(), 128);
        // A table read with 128 is edited the same way; one deleted, one fits.
        let mut ed = editor(&disk);
        assert_eq!(
            refused(&mut ed, |e| e.add(add).map(|_| ())),
            EditError::Full
        );
        assert!(ed.delete(g(64)).is_ok());
        assert!(ed.add(add).is_ok());
        let back = check_both(&written(&disk, &ed));
        assert_eq!(back.partitions.len(), 128);
        // The entry `g(64)` left, not the end: no other partition moves.
        assert_eq!(back.partitions[63].guid, g(500));
        assert_eq!(back.partitions[63].index, 63);
        assert_eq!(back.partitions[127].guid, g(128));
    }
}

#[test]
fn a_zero_type_guid() {
    let sector = 512;
    let disk = made(sector, 16 * mib(sector), &[]);
    let mut ed = editor(&disk);
    let n = units("none");
    let add = Add {
        kind: Guid::default(),
        ..part(g(1), &n, Place::Largest, None)
    };
    assert_eq!(
        refused(&mut ed, |e| e.add(add).map(|_| ())),
        EditError::ZeroType
    );
    assert_eq!(written(&disk, &ed), disk);
}

#[test]
fn a_duplicate_unique_guid() {
    let sector = 512;
    let m = mib(sector);
    let other = Guid([0x77; 16]); // a type no constant names
    let disk = made(sector, 16 * m, &[(other, g(1), m, 2 * m - 1, "one")]);
    let mut ed = editor(&disk);
    let n = units("two");
    let mut dupes = vec![g(1), DISK, Guid::default(), other];
    dupes.extend(TYPES);
    for guid in dupes {
        let add = part(guid, &n, Place::Largest, None);
        assert_eq!(
            refused(&mut ed, |e| e.add(add).map(|_| ())),
            EditError::NotUnique
        );
    }
    // The new partition's own type, too.
    let own = Add {
        kind: Guid([0x78; 16]),
        ..part(Guid([0x78; 16]), &n, Place::Largest, None)
    };
    assert_eq!(
        refused(&mut ed, |e| e.add(own).map(|_| ())),
        EditError::NotUnique
    );
    assert_eq!(written(&disk, &ed), disk);
    // A table that already has two partitions of one GUID cannot be written
    // back, so it is not edited. The twin has an entry of its own, so the
    // GUID is what is refused (review rc290, LOW 3).
    let mut table = read(&mut disk.clone()).unwrap();
    let mut twin = table.partitions[0].clone();
    (twin.index, twin.first, twin.last) = (1, 3 * m, 4 * m - 1);
    table.partitions.push(twin);
    let why = Editor::new(table, &mbr(&disk), sector, disk.sectors).unwrap_err();
    assert_eq!(why, EditError::Unwritable(Error::BadLayout));
}

#[test]
fn a_table_read_from_the_backup() {
    for sector in SIZES {
        let m = mib(sector);
        let disk = gapped(sector, 4 * m);
        // The primary header spoiled, or one bit of the primary array.
        for array in [false, true] {
            let mut bad = disk.clone();
            match array {
                false => bad.data.insert(1, vec![0; sector]).map(drop).unwrap(),
                true => bad.data.get_mut(&2).unwrap()[40] ^= 1,
            }
            let table = read(&mut bad.clone()).unwrap();
            assert!(table.from_backup);
            // Repaired only when asked (review rc290, MEDIUM).
            assert_eq!(
                Editor::new(table.clone(), &mbr(&bad), sector, disk.sectors),
                Err(EditError::FromBackup)
            );
            let mut ed = Editor::allowing(table, &mbr(&bad), sector, disk.sectors, REPAIR).unwrap();
            assert!(ed.table().from_backup, "kept");
            // Unedited, the write puts back the primary copy byte for byte.
            assert_eq!(written(&bad, &ed), disk);
            let n = units("added");
            let dup = part(g(1), &n, Place::Largest, None);
            assert_eq!(
                refused(&mut ed, |e| e.add(dup).map(|_| ())),
                EditError::NotUnique
            );
            ed.add(part(g(3), &n, Place::Largest, Some(m))).unwrap();
            assert_eq!(ed.grow(g(3), None).unwrap().last, 6 * m - 1);
            assert!(ed.table().from_backup, "kept through edits");
            // Written, both copies are whole and the primary is read again.
            let back = check_both(&written(&bad, &ed));
            assert!(!back.from_backup);
            assert_eq!(back.partitions.len(), 3);
        }
    }
}

#[test]
fn overlaps_and_sectors_outside_the_usable_lbas_are_refused() {
    for sector in SIZES {
        let m = mib(sector);
        let sectors = 16 * m;
        let lu = last_usable_in(sector, sectors);
        let disk = made(
            sector,
            sectors,
            &[
                (KAI_DATA_TYPE, g(1), m, 2 * m - 1, "a"),
                (KAI_R_TYPE, g(2), 4 * m, 5 * m - 1, "b"),
            ],
        );
        let mut ed = editor(&disk);
        let n = units("c");
        let at = |first, last| Place::In(Extent { first, last });
        for (place, size, why) in [
            (at(2 * m - 1, 3 * m), None, EditError::Overlap),
            (at(3 * m, 4 * m), None, EditError::Overlap),
            (at(0, 3 * m), None, EditError::OutsideUsable),
            (at(1, m - 1), None, EditError::OutsideUsable),
            (at(lu - 5, lu + 1), None, EditError::OutsideUsable),
            (at(sectors - 1, sectors - 1), None, EditError::OutsideUsable),
            (at(3 * m, 2 * m), None, EditError::OutsideUsable),
            (at(u64::MAX - 1, u64::MAX), None, EditError::OutsideUsable),
            (at(2 * m, 3 * m), Some(0), EditError::NoSpace),
            (at(2 * m, 3 * m), Some(u64::MAX), EditError::NoSpace),
            // Over a partition and past the last usable LBA too: the overlap
            // is what is given (review rc290, LOW 3).
            (at(4 * m, lu + 1), None, EditError::Overlap),
            (at(5 * m - 1, sectors + 5), None, EditError::Overlap),
        ] {
            let add = part(g(3), &n, place, size);
            assert_eq!(
                refused(&mut ed, |e| e.add(add).map(|_| ())),
                why,
                "{place:?}"
            );
        }
        for (guid, size, why) in [
            (g(1), Some(3 * m + 1), EditError::Overlap),
            (g(1), Some(lu), EditError::Overlap),
            (g(1), Some(m - 1), EditError::Shrink),
            (g(2), Some(lu - 4 * m + 2), EditError::OutsideUsable),
            (g(2), Some(u64::MAX), EditError::OutsideUsable),
            (g(9), None, EditError::NoPartition),
        ] {
            let grow = |e: &mut Editor| e.grow(guid, size).map(|_| ());
            assert_eq!(refused(&mut ed, grow), why, "{guid:?} to {size:?}");
        }
        assert_eq!(ed.delete(g(9)).unwrap_err(), EditError::NoPartition);
        assert_eq!(written(&disk, &ed), disk);
        // Each edge exactly: `a` to the sector before `b`, `b` to the last
        // usable LBA.
        assert_eq!(ed.grow(g(1), Some(3 * m)).unwrap().last, 4 * m - 1);
        assert_eq!(ed.grow(g(2), Some(lu - 4 * m + 1)).unwrap().last, lu);
        written(&disk, &ed);
    }
}

/// A change made to a table read from a disk, before it is edited.
type TableEdit<'a> = &'a dyn Fn(&mut Table);

#[test]
fn tables_the_writer_cannot_rewrite_are_not_edited() {
    let sector = 512;
    let m = mib(sector);
    let sectors = 16 * m;
    let disk = gapped(sector, m);
    let table = read(&mut disk.clone()).unwrap();
    let lba0 = mbr(&disk);
    let with = |edit: TableEdit| {
        let mut t = table.clone();
        edit(&mut t);
        Editor::new(t, &lba0, sector, sectors)
    };
    let p = |index, guid, first, last| Partition {
        index,
        kind: KAI_DATA_TYPE,
        guid,
        first,
        last,
        attributes: 0,
        name: "p".into(),
    };
    assert!(with(&|_| {}).is_ok());
    for size in [0, 1024, 2048, 8192] {
        assert_eq!(
            Editor::new(table.clone(), &lba0, size, sectors),
            Err(EditError::SectorSize)
        );
    }
    // Not this disk's: smaller than its table, too small for a GPT, or too
    // many bytes to count.
    for n in [8 * m, 10, 0, u64::MAX] {
        assert_eq!(
            Editor::new(table.clone(), &lba0, sector, n),
            Err(EditError::Geometry),
            "{n}"
        );
    }
    let geometry: [(&str, TableEdit); 4] = [
        ("first usable over the header", &|t| t.first_usable = 1),
        ("backwards", &|t| t.first_usable = t.last_usable + 1),
        ("over the backup header", &|t| t.last_usable = sectors - 1),
        ("nothing the writer can use", &|t| {
            t.partitions.clear();
            t.first_usable = sectors - 20;
            t.last_usable = sectors - 2;
        }),
    ];
    for (what, edit) in geometry {
        assert_eq!(with(edit), Err(EditError::Geometry), "{what}");
    }
    let unwritable = Err(EditError::Unwritable(Error::BadLayout));
    // 129 partitions; a zero type; a zero disk GUID; a partition where the
    // writer puts its array (from a table with a smaller one).
    assert_eq!(
        with(&|t| {
            t.partitions = (0..129)
                .map(|i| p(i, g(10 + i), 3 * m + 2 * i as u64, 3 * m + 2 * i as u64))
                .collect();
        }),
        unwritable
    );
    assert_eq!(
        with(&|t| t.partitions[0].kind = Guid::default()),
        unwritable
    );
    assert_eq!(with(&|t| t.disk_guid = Guid::default()), unwritable);
    assert_eq!(
        with(&|t| {
            t.first_usable = 3;
            t.partitions.push(p(9, g(9), 3, 40));
        }),
        unwritable
    );
    // Outside the table's own usable range, though inside the writer's.
    let narrow = |t: &mut Table| {
        t.first_usable = 3 * m;
        t.partitions.retain(|p| p.guid == g(2));
    };
    // A first usable LBA other than diskmap's is another layout's: the
    // writer would give the sectors before it to the table (review r425,
    // MEDIUM 2), so it is refused, not narrowed to.
    assert_eq!(with(&narrow), Err(EditError::Layout));
    assert_eq!(
        with(&|t| {
            narrow(t);
            t.partitions.push(p(9, g(9), 2 * m, 2 * m));
        }),
        Err(EditError::OutsideUsable)
    );
    // A name the reader would cut at its NUL.
    assert_eq!(
        with(&|t| t.partitions[0].name = "a\0b".into()),
        Err(EditError::BadName)
    );
}

/// A disk grown since its table was written: refused unless asked for
/// (`Allow::grown`); then the old range is edited, and once written and
/// read again the new end is offered.
#[test]
fn a_grown_disk_offers_its_new_end_after_a_write() {
    for sector in SIZES {
        let m = mib(sector);
        let small = gapped(sector, m);
        let mut disk = Sparse::new(sector, 32 * m);
        disk.data = small.data.clone();
        let old = last_usable_in(sector, 16 * m);
        let table = read(&mut disk.clone()).unwrap();
        assert_eq!(
            Editor::new(table.clone(), &mbr(&disk), sector, disk.sectors),
            Err(EditError::Grown)
        );
        let mut ed = Editor::allowing(table, &mbr(&disk), sector, disk.sectors, GROWN).unwrap();
        assert_eq!(ed.table().last_usable, old);
        assert_eq!(
            refused(&mut ed, |e| e.grow(g(2), None).map(|_| ())),
            EditError::NoSpace
        );
        let disk = written(&disk, &ed);
        let mut ed = editor(&disk);
        let new = last_usable_in(sector, 32 * m);
        assert_eq!(ed.table().last_usable, new);
        assert_eq!(ed.grow(g(2), None).unwrap().last, new);
        written(&disk, &ed);
    }
}
