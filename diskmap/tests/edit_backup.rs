//! A table read from the primary whose backup copy is bad (review rc297,
//! MEDIUM, the mirror of rc290's): a write puts the backup back over
//! whatever holds its sectors now, so the table is taken only when asked
//! (`Allow::repair`), and the bad copy is written first, so a write cut short
//! after any sector reads as the old table or the new. A backup is bad when
//! its array is not right after the usable range, or its usable range is not
//! the primary's, and a write cut between the copies leaves one bad (review
//! rc299).

mod common;

use common::*;
use diskmap::{
    Allow, EditError, Editor, KAI_CACHE_TYPE, KAI_DATA_TYPE, Place, crc32, entry_sectors,
    last_usable_in, read,
};

const SIZES: [usize; 2] = [512, 4096];

const BOTH: Allow = Allow {
    grown: true,
    repair: true,
};

/// Two partitions: data over 1 to 32 MiB, cache from there to the end.
fn two(sector: usize, sectors: u64) -> Sparse {
    let m = mib(sector);
    let lu = last_usable_in(sector, sectors);
    made(
        sector,
        sectors,
        &[
            (KAI_DATA_TYPE, g(1), m, 32 * m - 1, "data"),
            (KAI_CACHE_TYPE, g(2), 32 * m, lu, "cache"),
        ],
    )
}

/// The LBAs `ed` writes, in order.
fn lbas(ed: &Editor) -> Vec<u64> {
    ed.write().unwrap().iter().map(|(lba, _)| *lba).collect()
}

/// Every prefix of what `ed` writes to `disk`, one sector at a time, reads
/// as the table on `disk` or the one `ed` holds. Returns how many prefixes
/// read as each.
fn every_prefix(disk: &Sparse, ed: &Editor) -> (usize, usize) {
    let old = read(&mut disk.clone()).unwrap().partitions;
    let new = &ed.table().partitions;
    assert_ne!(&old, new, "an edit to tell apart");
    let (mut olds, mut news) = (0, 0);
    let mut cut = disk.clone();
    let mut n = 0;
    let mut check = |cut: &Sparse, n: usize| match read(&mut cut.clone()) {
        Ok(t) if t.partitions == old => olds += 1,
        Ok(t) if t.partitions == *new => news += 1,
        other => panic!("{n} sectors in: {other:?}"),
    };
    check(&cut, n);
    for (lba, bytes) in ed.write().unwrap() {
        for (i, s) in bytes.chunks(disk.sector).enumerate() {
            cut.put(&[(lba + i as u64, s.to_vec())]);
            n += 1;
            check(&cut, n);
        }
    }
    (olds, news)
}

/// `mdadm --metadata=1.0` run over a whole GPT disk (it warns that the
/// partition table will be lost, and the user goes on) puts its superblock
/// at (sectors - 16) & !7, inside the backup's array, and leaves LBA 0 and
/// the primary as they were. The table reads from the primary, but a write
/// puts the backup's array over the superblock: refused unless asked,
/// whatever else is allowed. Asked, the backup is written first, so every
/// prefix reads.
#[test]
fn an_md_superblock_in_the_backup_is_written_over_only_when_asked() {
    let sector = 512;
    let m = mib(sector);
    let es = entry_sectors(sector);
    for sectors in [64 * m, 1_953_525_168] {
        let disk = two(sector, sectors);
        let last = sectors - 1;
        let sb = (sectors - 16) & !7;
        assert!(last - es < sb && sb < last, "in the backup's array");
        let mut superblock = vec![0u8; sector];
        superblock[..4].copy_from_slice(&0xA92B_4EFCu32.to_le_bytes());
        superblock[4..8].copy_from_slice(&1u32.to_le_bytes());
        let mut md = disk.clone();
        md.put(&[(sb, superblock.clone())]);
        let table = read(&mut md.clone()).unwrap();
        assert!(!table.from_backup && !table.backup_ok);
        let lba0 = mbr(&md);
        let take = |allow| Editor::allowing(table.clone(), &lba0, sector, sectors, allow);
        let new = Editor::new(table.clone(), &lba0, sector, sectors);
        assert_eq!(new, Err(EditError::BadBackup));
        assert_eq!(take(GROWN), Err(EditError::BadBackup));
        assert!(take(BOTH).is_ok());
        let mut ed = take(REPAIR).unwrap();
        assert!(!ed.table().backup_ok, "kept");
        // The backup first, then the primary; LBA 0 is left as it is.
        assert_eq!(lbas(&ed), [last - es, last, 1, 2]);
        // Unedited, the write puts back the disk diskmap made.
        assert_eq!(written(&md, &ed), disk);
        ed.delete(g(2)).unwrap();
        assert!(!ed.table().backup_ok, "kept through edits");
        // Old until the new backup is whole and the primary header lands.
        let (olds, news) = every_prefix(&md, &ed);
        assert_eq!((olds, news), (es as usize + 2, 1 + es as usize));
        let out = written(&md, &ed);
        assert_ne!(out.sector_at(sb), superblock);
        assert_eq!(check_both(&out).partitions.len(), 1);
    }
}

/// Swap on a 4Kn GPT disk, made by `mkswap` without `-f`: the GPT copies
/// stay whole until swap uses its last pages, over the backup. Its header is
/// in LBA 0, past the MBR's 512 bytes, so LBA 0 is not GPT's and nothing is
/// taken (review rc297, LOW 1). With LBA 0 a protective MBR alone, the
/// backup gone is refused unless asked, as the md superblock is.
#[test]
fn swap_pages_over_a_4kn_backup() {
    let sector = 4096;
    let m = mib(sector);
    let es = entry_sectors(sector);
    let sectors = 64 * m;
    let last = sectors - 1;
    let disk = two(sector, sectors);
    let mut swap = disk.clone();
    let mut lba0 = disk.sector_at(0);
    lba0[1024..1028].copy_from_slice(&1u32.to_le_bytes());
    lba0[1028..1032].copy_from_slice(&u32::try_from(last).unwrap().to_le_bytes());
    lba0[4086..].copy_from_slice(b"SWAPSPACE2");
    swap.put(&[
        (0, lba0),
        (last - es, vec![0xC3; (es as usize + 1) * sector]),
    ]);
    let table = read(&mut swap.clone()).unwrap();
    assert!(!table.from_backup && !table.backup_ok);
    for allow in [Allow::default(), GROWN, REPAIR, BOTH] {
        let ed = Editor::allowing(table.clone(), &mbr(&swap), sector, sectors, allow);
        assert_eq!(ed, Err(EditError::ForeignMbr), "{allow:?}");
    }
    let mut gone = swap.clone();
    gone.put(&[(0, disk.sector_at(0))]);
    let table = read(&mut gone.clone()).unwrap();
    let lba0 = mbr(&gone);
    let new = Editor::new(table.clone(), &lba0, sector, sectors);
    assert_eq!(new, Err(EditError::BadBackup));
    let mut ed = Editor::allowing(table, &lba0, sector, sectors, REPAIR).unwrap();
    let n = units("n");
    ed.delete(g(2)).unwrap();
    ed.add(part(g(3), &n, Place::Largest, Some(m))).unwrap();
    assert_eq!(lbas(&ed), [last - es, last, 1, 2]);
    let (olds, news) = every_prefix(&gone, &ed);
    assert_eq!((olds, news), (es as usize + 2, 1 + es as usize));
    let out = written(&gone, &ed);
    assert_ne!(out.sector_at(last), vec![0xC3; sector], "the backup header");
    assert_eq!(check_both(&out).partitions.len(), 2);
}

/// A backup that reads whole but is another table's (an older one a tool
/// left, with one partition fewer): a write puts this table's backup over
/// it, so it is refused unless asked, as a bad one is.
#[test]
fn a_backup_of_another_table_is_bad() {
    for sector in SIZES {
        let m = mib(sector);
        let es = entry_sectors(sector);
        let sectors = 64 * m;
        let disk = two(sector, sectors);
        let older = made(sector, sectors, &[(KAI_DATA_TYPE, g(1), m, 2 * m - 1, "d")]);
        let at = sectors - 1 - es;
        let mut mixed = disk.clone();
        mixed.put(&[(at, older.run(at, es + 1))]);
        let table = read(&mut mixed.clone()).unwrap();
        assert!(!table.from_backup && !table.backup_ok);
        assert_eq!(
            table.partitions,
            read(&mut disk.clone()).unwrap().partitions
        );
        let lba0 = mbr(&mixed);
        let new = Editor::new(table.clone(), &lba0, sector, sectors);
        assert_eq!(new, Err(EditError::BadBackup));
        let ed = Editor::allowing(table, &lba0, sector, sectors, REPAIR).unwrap();
        assert_eq!(written(&mixed, &ed), disk);
    }
}

/// On a grown disk the backup checked is the one the primary names, at the
/// old end, not the disk's last LBA. Whole, the disk is taken with
/// `Allow::grown` alone (`edit_grown.rs`); bad, `Allow::repair` is needed
/// too, since the write zeroes that old backup header.
#[test]
fn a_grown_disk_s_old_backup_is_the_one_checked() {
    for sector in SIZES {
        let m = mib(sector);
        let es = entry_sectors(sector);
        let small = made(
            sector,
            16 * m,
            &[
                (KAI_DATA_TYPE, g(1), m, 2 * m - 1, "data"),
                (KAI_CACHE_TYPE, g(2), 3 * m, 4 * m - 1, "cache"),
            ],
        );
        let mut disk = Sparse::new(sector, 32 * m);
        disk.data = small.data;
        let table = read(&mut disk.clone()).unwrap();
        assert!(table.backup_ok, "the old backup, at {}", table.alternate);
        assert_eq!(disk.sector_at(32 * m - 1), vec![0; sector]);
        // One sector of the old backup's array is something else's now.
        disk.put(&[(16 * m - 1 - es, vec![0xC3; sector])]);
        let table = read(&mut disk.clone()).unwrap();
        assert!(!table.from_backup && !table.backup_ok);
        let lba0 = mbr(&disk);
        let take = |allow| Editor::allowing(table.clone(), &lba0, sector, disk.sectors, allow);
        assert_eq!(take(Allow::default()), Err(EditError::Grown));
        assert_eq!(take(REPAIR), Err(EditError::Grown));
        assert_eq!(take(GROWN), Err(EditError::BadBackup));
        let mut ed = take(BOTH).unwrap();
        ed.delete(g(2)).unwrap();
        let last = disk.sectors - 1;
        assert_eq!(lbas(&ed), [last - es, last, 1, 2, 16 * m - 1]);
        let (olds, news) = every_prefix(&disk, &ed);
        assert!(olds > 1 && news > 1);
        assert_eq!(check_both(&written(&disk, &ed)).partitions.len(), 1);
    }
}

/// `disk` with the header at `lba` changed by `edit` and its CRC made good
/// again, as a tool that writes its own header would leave it.
fn reheadered(disk: &Sparse, lba: u64, edit: impl Fn(&mut [u8])) -> Sparse {
    let mut h = disk.sector_at(lba);
    edit(&mut h);
    h[16..20].fill(0);
    let crc = crc32(&h[..92]);
    h[16..20].copy_from_slice(&crc.to_le_bytes());
    let mut out = disk.clone();
    out.put(&[(lba, h)]);
    out
}

/// `disk` read from its backup alone, the primary header zeroed.
fn backup_alone(disk: &Sparse) -> diskmap::Table {
    let mut alone = disk.clone();
    alone.put(&[(1, vec![0; disk.sector])]);
    read(&mut alone).expect("the backup reads alone")
}

/// A backup header rewritten to name the primary's array, at LBA 2, with
/// its CRC made good (review rc299, LOW 1). No known tool writes one, but it
/// reads whole and holds this table, while the sectors a write puts the
/// backup's array over go unread: here md 1.0's superblock, as in
/// `an_md_superblock_in_the_backup_is_written_over_only_when_asked`. A
/// backup's array must be after the usable range, where diskmap and every
/// tool, on a disk laid out as diskmap's, put it, so this backup is bad, and the superblock is written
/// over only when asked.
#[test]
fn a_backup_whose_array_is_elsewhere_is_bad() {
    for sector in SIZES {
        let m = mib(sector);
        let es = entry_sectors(sector);
        let sectors = 64 * m;
        let last = sectors - 1;
        let disk = two(sector, sectors);
        // md counts in 512-byte sectors: LBA S - 2 on 4Kn.
        let sb = ((sectors * sector as u64 / 512 - 16) & !7) * 512 / sector as u64;
        assert!(last - es <= sb && sb < last, "in the backup's array");
        let mut superblock = vec![0u8; sector];
        superblock[..4].copy_from_slice(&0xA92B_4EFCu32.to_le_bytes());
        let mut md = reheadered(&disk, last, |h| {
            h[72..80].copy_from_slice(&2u64.to_le_bytes());
        });
        md.put(&[(sb, superblock.clone())]);
        let backup = backup_alone(&md);
        assert_eq!(backup.entries_at, 2);
        let want = read(&mut disk.clone()).unwrap();
        assert_eq!(backup.partitions, want.partitions, "it holds the table");
        let table = read(&mut md.clone()).unwrap();
        assert!(!table.from_backup && !table.backup_ok);
        let lba0 = mbr(&md);
        let new = Editor::new(table.clone(), &lba0, sector, sectors);
        assert_eq!(new, Err(EditError::BadBackup));
        let ed = Editor::allowing(table, &lba0, sector, sectors, REPAIR).unwrap();
        // Asked, the write puts back the disk diskmap made, over the
        // superblock.
        assert_eq!(written(&md, &ed), disk);
    }
}

/// A backup whose LastUsableLBA is the primary's less one, with its CRC
/// made good (review rc299, LOW 2). In UEFI (§5.3.2) LastUsableLBA is the
/// last block a partition the array describes may use, and the entries
/// (§5.3.3) lie inside FirstUsableLBA..LastUsableLBA; the backup header is
/// the primary's copy, its own only in where it lies (its LBA, the other's,
/// its array's). A backup giving another range is not this table's copy,
/// whichever copy is right, as Linux's `compare_gpts` finds too: the
/// primary is read and its backup is bad, so the table is taken only when
/// asked, and the write puts the primary's range in the backup. No
/// partition here reaches the last usable LBA, so the backup alone reads,
/// and only the range tells the two apart.
#[test]
fn a_backup_with_another_last_usable_lba_is_bad() {
    for sector in SIZES {
        let m = mib(sector);
        let sectors = 64 * m;
        let last = sectors - 1;
        let lu = last_usable_in(sector, sectors);
        let disk = made(
            sector,
            sectors,
            &[(KAI_DATA_TYPE, g(1), m, 32 * m - 1, "d")],
        );
        let short = reheadered(&disk, last, |h| {
            h[48..56].copy_from_slice(&(lu - 1).to_le_bytes());
        });
        let backup = backup_alone(&short);
        // Its array is where it was, right after the primary's range.
        assert_eq!((backup.last_usable, backup.entries_at), (lu - 1, lu + 1));
        let table = read(&mut short.clone()).unwrap();
        assert_eq!(table.last_usable, lu);
        assert_eq!(table.partitions, backup.partitions);
        assert!(!table.from_backup && !table.backup_ok);
        let lba0 = mbr(&short);
        let new = Editor::new(table.clone(), &lba0, sector, sectors);
        assert_eq!(new, Err(EditError::BadBackup));
        let ed = Editor::allowing(table, &lba0, sector, sectors, REPAIR).unwrap();
        assert_eq!(written(&short, &ed), disk);
    }
}

/// A whole backup with a gap after the usable range (sfdisk's `last-lba:`;
/// both headers say a LastUsableLBA one lower, the arrays stay where they
/// were; review r443). Its array is inside the spec's window, after the
/// usable range and ending before its header, so it is whole: `backup_ok`
/// is not "the array is where diskmap writes it". The editor still refuses
/// the disk as `Layout` before any write, so no sector outside the table is
/// ever covered. (The window's other edges are tested by
/// `a_backup_whose_array_is_elsewhere_is_bad`: an array at LBA 2 is before
/// the usable range. One that reaches its header cannot be made whole, since
/// its last sector would be the header.)
#[test]
fn a_backup_with_a_gap_after_the_usable_range_is_whole() {
    for sector in SIZES {
        let m = mib(sector);
        let sectors = 64 * m;
        let last = sectors - 1;
        let lu = last_usable_in(sector, sectors);
        let disk = made(
            sector,
            sectors,
            &[(KAI_DATA_TYPE, g(1), m, 32 * m - 1, "d")],
        );
        let lower = |h: &mut [u8]| h[48..56].copy_from_slice(&(lu - 1).to_le_bytes());
        let gap = reheadered(&reheadered(&disk, 1, lower), last, lower);
        let table = read(&mut gap.clone()).unwrap();
        assert_eq!((table.last_usable, table.alternate), (lu - 1, last));
        assert!(!table.from_backup && table.backup_ok);
        assert_eq!(backup_alone(&gap).entries_at, lu + 1, "a gap of one");
        let lba0 = mbr(&gap);
        for allow in [Allow::default(), BOTH] {
            let ed = Editor::allowing(table.clone(), &lba0, sector, sectors, allow);
            assert_eq!(ed, Err(EditError::Layout), "{allow:?}");
        }
    }
}

/// What the next `Editor::new` says of each prefix of what `ed` writes to
/// `start`, one sector at a time from none to all, as runs of (refusal,
/// prefixes), `None` where it takes the table. Every prefix is taken when
/// asked (`Allow` both ways), and that write puts both copies in step.
fn after_each_cut(start: &Sparse, ed: &Editor) -> Vec<(Option<EditError>, usize)> {
    let (sector, sectors) = (start.sector, start.sectors);
    let lba0 = mbr(start);
    let mut each = Vec::new();
    for (lba, bytes) in ed.write().unwrap() {
        for (i, s) in bytes.chunks(sector).enumerate() {
            each.push((lba + i as u64, s.to_vec()));
        }
    }
    let mut runs: Vec<(Option<EditError>, usize)> = Vec::new();
    for n in 0..=each.len() {
        let mut cut = start.clone();
        cut.put(&each[..n]);
        let table = read(&mut cut.clone()).unwrap_or_else(|e| panic!("{n} in: {e:?}"));
        let said = Editor::new(table.clone(), &lba0, sector, sectors).err();
        match runs.last_mut() {
            Some((was, count)) if *was == said => *count += 1,
            _ => runs.push((said, 1)),
        }
        let again = Editor::allowing(table, &lba0, sector, sectors, BOTH).unwrap();
        written(&cut, &again);
    }
    runs
}

/// A write cut short between the copies leaves the next `Editor::new`
/// asking for repair (review rc299, LOW 3), as `Editor::write` says. The
/// edit deletes the second partition, whose entry is in the array's first
/// sector, so each copy is new once its header and that sector land.
/// - Primary first: the primary header alone is bad (`FromBackup`), then
///   the backup is the old table's (`BadBackup`) until its header lands.
/// - Backup first, when it was bad: `BadBackup` until the primary header
///   lands, then `FromBackup` until the array's first sector does; the rest
///   of the array is as it was, so the table is taken from there.
/// - Grown: the old table, refused as `Grown`, until the primary header
///   lands, then `FromBackup` until the array's first sector does; taken
///   from there, the old backup header not yet zeroed.
#[test]
fn a_write_cut_between_the_copies_asks_for_repair() {
    use EditError::{BadBackup, FromBackup, Grown};
    for sector in SIZES {
        let m = mib(sector);
        let es = entry_sectors(sector) as usize;
        let sectors = 64 * m;
        let disk = two(sector, sectors);
        let mut ed = editor(&disk);
        ed.delete(g(2)).unwrap();
        let runs = [
            (None, 1),
            (Some(FromBackup), 1),
            (Some(BadBackup), 2 * es),
            (None, 1),
        ];
        assert_eq!(after_each_cut(&disk, &ed), runs);
        let mut bad = disk.clone();
        bad.put(&[(sectors - 1 - es as u64, vec![0xC3; sector])]);
        let table = read(&mut bad.clone()).unwrap();
        let mut ed = Editor::allowing(table, &mbr(&bad), sector, sectors, REPAIR).unwrap();
        ed.delete(g(2)).unwrap();
        let runs = [(Some(BadBackup), es + 2), (Some(FromBackup), 1), (None, es)];
        assert_eq!(after_each_cut(&bad, &ed), runs);
        let small = made(
            sector,
            16 * m,
            &[
                (KAI_DATA_TYPE, g(1), m, 2 * m - 1, "data"),
                (KAI_CACHE_TYPE, g(2), 3 * m, 4 * m - 1, "cache"),
            ],
        );
        let mut grown = Sparse::new(sector, 32 * m);
        grown.data = small.data;
        let table = read(&mut grown.clone()).unwrap();
        let lba0 = mbr(&grown);
        let mut ed = Editor::allowing(table, &lba0, sector, grown.sectors, GROWN).unwrap();
        ed.delete(g(2)).unwrap();
        let runs = [(Some(Grown), es + 2), (Some(FromBackup), 1), (None, es + 1)];
        assert_eq!(after_each_cut(&grown, &ed), runs);
    }
}
