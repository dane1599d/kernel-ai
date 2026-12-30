//! A disk grown since its table was written (review r425: MEDIUM 3, LOW 3):
//! refused unless the caller asks (`Allow::grown`); then the backup copy is
//! written at the new end before the primary, so a write cut short after
//! any sector still reads as the old table or the new, and the old backup
//! header is zeroed last, so the disk seen at its old size again does not
//! read the table from before the edit.

mod common;

use common::*;
use diskmap::{
    Allow, EditError, Editor, Error, KAI_CACHE_TYPE, KAI_DATA_TYPE, Partition, Place,
    entry_sectors, last_usable_in, read,
};

const SIZES: [usize; 2] = [512, 4096];

/// A table of two partitions made on a disk of `small` sectors, on a disk
/// of `sectors`.
fn moved(sector: usize, small: u64, sectors: u64) -> Sparse {
    let m = mib(sector);
    let made = made(
        sector,
        small,
        &[
            (KAI_DATA_TYPE, g(1), m, 2 * m - 1, "data"),
            (KAI_CACHE_TYPE, g(2), 3 * m, 4 * m - 1, "cache"),
        ],
    );
    let mut disk = Sparse::new(sector, sectors);
    disk.data = made.data;
    disk
}

fn grown(disk: &Sparse) -> Editor {
    let table = read(&mut disk.clone()).unwrap();
    Editor::allowing(table, &mbr(disk), disk.sector, disk.sectors, GROWN).unwrap()
}

/// `writes`, one sector at a time, in order.
fn sectors_of(writes: &[(u64, Vec<u8>)], sector: usize) -> Vec<(u64, Vec<u8>)> {
    let mut out = Vec::new();
    for (lba, bytes) in writes {
        for (i, s) in bytes.chunks(sector).enumerate() {
            out.push((lba + i as u64, s.to_vec()));
        }
    }
    out
}

/// Every prefix of what `ed` writes to `disk`, one sector at a time, reads
/// as the table on `disk` or the one `ed` holds, and the whole write as the
/// new one. Returns how many prefixes read as each.
fn every_prefix(disk: &Sparse, ed: &Editor) -> (usize, usize) {
    let old = read(&mut disk.clone()).unwrap().partitions;
    let new = &ed.table().partitions;
    assert_ne!(&old, new, "an edit to tell apart");
    let each = sectors_of(&ed.write().unwrap(), disk.sector);
    let (mut olds, mut news) = (0, 0);
    for n in 0..=each.len() {
        let mut cut = disk.clone();
        cut.put(&each[..n]);
        let got = read(&mut cut).unwrap_or_else(|e| panic!("{n} sectors in: {e:?}"));
        match got.partitions {
            p if p == old => olds += 1,
            p if p == *new => news += 1,
            p => panic!("{n} sectors in: {p:?}"),
        }
    }
    let mut whole = disk.clone();
    whole.put(&each);
    assert_eq!(read(&mut whole).unwrap().partitions, *new);
    (olds, news)
}

#[test]
fn a_grown_disk_is_taken_only_when_asked() {
    for sector in SIZES {
        let m = mib(sector);
        let disk = moved(sector, 16 * m, 32 * m);
        let table = read(&mut disk.clone()).unwrap();
        assert_eq!(table.alternate, 16 * m - 1, "the old backup header");
        let lba0 = mbr(&disk);
        assert_eq!(
            Editor::new(table.clone(), &lba0, sector, disk.sectors),
            Err(EditError::Grown)
        );
        // Asked to repair from the backup instead, it is still refused.
        assert_eq!(
            Editor::allowing(table.clone(), &lba0, sector, disk.sectors, REPAIR),
            Err(EditError::Grown)
        );
        let ed = Editor::allowing(table, &lba0, sector, disk.sectors, GROWN).unwrap();
        assert_eq!(ed.table().last_usable, last_usable_in(sector, 16 * m));
        // Not grown: allowed to be, it is taken as `new` takes it.
        let disk = moved(sector, 32 * m, 32 * m);
        let table = read(&mut disk.clone()).unwrap();
        assert_eq!(
            Editor::allowing(table.clone(), &lba0, sector, disk.sectors, GROWN),
            Editor::new(table, &lba0, sector, disk.sectors)
        );
    }
}

/// The new backup at the new end, a flush, the primary, a flush, then zeros
/// over the old backup header: every sector of the way the disk reads.
#[test]
fn a_grown_write_puts_the_backup_first_and_every_prefix_reads() {
    for sector in SIZES {
        let m = mib(sector);
        let es = entry_sectors(sector);
        let disk = moved(sector, 16 * m, 32 * m);
        let mut ed = grown(&disk);
        let n = units("new");
        ed.add(part(g(3), &n, Place::Largest, Some(m))).unwrap();
        let last = disk.sectors - 1;
        let lbas: Vec<u64> = ed.write().unwrap().iter().map(|(lba, _)| *lba).collect();
        assert_eq!(lbas, [last - es, last, 1, 2, 16 * m - 1]);
        let (olds, news) = every_prefix(&disk, &ed);
        // Old until the primary header lands, new from then on.
        assert_eq!((olds, news), (es as usize + 1 + 1, 1 + es as usize + 1));
        let out = written(&disk, &ed);
        assert_eq!(out.sector_at(16 * m - 1), vec![0; sector]);
        // LBA 0 is left as it was: the protective MBR's size field still
        // gives the disk's old size (review rc290, LOW 4).
        assert!(protective(&out.sector_at(0), 16 * m));
        // Read again, the new end is the table's.
        let ed = editor(&out);
        assert_eq!(ed.table().last_usable, last_usable_in(sector, 32 * m));
        assert_eq!(ed.table().alternate, last);
    }
}

/// Not grown, the primary goes first: every prefix reads as one table too.
#[test]
fn every_prefix_of_a_write_reads() {
    for sector in SIZES {
        let m = mib(sector);
        let disk = moved(sector, 32 * m, 32 * m);
        let mut ed = editor(&disk);
        ed.delete(g(1)).unwrap();
        ed.grow(g(2), None).unwrap();
        let (olds, news) = every_prefix(&disk, &ed);
        assert!(olds > 1 && news > 1);
    }
}

/// Seen at its old size again (an HPA put back, an image copied back), the
/// disk does not read the table from before the edit: until the zeros land
/// it would, the edit undone.
#[test]
fn the_old_backup_header_is_zeroed_last() {
    for sector in SIZES {
        let m = mib(sector);
        let disk = moved(sector, 16 * m, 32 * m);
        let mut ed = grown(&disk);
        assert!(ed.delete(g(2)).is_ok());
        let writes = ed.write().unwrap();
        let at_old_size = |writes: &[(u64, Vec<u8>)]| {
            let mut d = disk.clone();
            d.put(writes);
            d.sectors = 16 * m;
            d.data.retain(|&lba, _| lba < 16 * m);
            read(&mut d)
        };
        let (zeros, rest) = writes.split_last().unwrap();
        assert_eq!(
            (zeros.0, zeros.1.iter().all(|&b| b == 0)),
            (16 * m - 1, true)
        );
        let undone = at_old_size(rest).unwrap();
        assert_eq!(undone.partitions.len(), 2, "the old table, from its backup");
        assert_eq!(at_old_size(&writes), Err(Error::NoTable));
    }
}

/// Grown by less than an array: the new backup array covers the old backup
/// header, so nothing else is zeroed, and every prefix still reads.
#[test]
fn a_disk_grown_by_a_few_sectors() {
    for sector in SIZES {
        let m = mib(sector);
        let es = entry_sectors(sector);
        let disk = moved(sector, 16 * m, 16 * m + 2);
        let mut ed = grown(&disk);
        ed.grow(g(1), None).unwrap();
        let last = disk.sectors - 1;
        let lbas: Vec<u64> = ed.write().unwrap().iter().map(|(lba, _)| *lba).collect();
        assert_eq!(lbas, [last - es, last, 1, 2]);
        let (olds, news) = every_prefix(&disk, &ed);
        assert!(olds > 1 && news > 1);
        written(&disk, &ed);
    }
}

/// Grown by exactly an array: the new backup array starts on the old backup
/// header, so nothing is zeroed after it. Grown by one sector more, the old
/// header lies just before the new array and is zeroed last (review rc290,
/// LOW 3: zeroing it when it is the new array's first sector would spoil
/// the backup).
#[test]
fn a_disk_grown_by_an_array_or_one_sector_more() {
    for sector in SIZES {
        let m = mib(sector);
        let es = entry_sectors(sector);
        for (by, zeroed) in [(es, false), (es + 1, true)] {
            let disk = moved(sector, 16 * m, 16 * m + by);
            let mut ed = grown(&disk);
            ed.grow(g(2), None).unwrap();
            let (last, old) = (disk.sectors - 1, 16 * m - 1);
            let lbas: Vec<u64> = ed.write().unwrap().iter().map(|(lba, _)| *lba).collect();
            let mut want = vec![last - es, last, 1, 2];
            match zeroed {
                true => want.push(old),
                false => assert_eq!(last - es, old, "the array over the old header"),
            }
            assert_eq!(lbas, want, "grown by {by}");
            let (olds, news) = every_prefix(&disk, &ed);
            assert!(olds > 1 && news > 1, "grown by {by}");
            // Both copies whole, the backup read alone too.
            let out = written(&disk, &ed);
            assert_eq!(out.sector_at(old) == vec![0; sector], zeroed);
        }
    }
}

/// A table laid out for a larger disk than this one is refused, grown or
/// not: its backup would be past the end.
#[test]
fn a_table_for_a_larger_disk_is_refused() {
    for sector in SIZES {
        let m = mib(sector);
        let disk = moved(sector, 32 * m, 32 * m);
        let table = read(&mut disk.clone()).unwrap();
        let lba0 = mbr(&disk);
        for sectors in [32 * m - 1, 32 * m - 10] {
            let ed = Editor::new(table.clone(), &lba0, sector, sectors);
            assert_eq!(ed, Err(EditError::Geometry), "{sectors}");
            for allow in [GROWN, REPAIR] {
                let ed = Editor::allowing(table.clone(), &lba0, sector, sectors, allow);
                assert_eq!(ed, Err(EditError::Geometry), "{sectors} {allow:?}");
            }
        }
    }
}

/// The table an editor holds keeps the entries and range it was read with
/// until it is read again; only the write moves the backup.
#[test]
fn a_grown_editor_s_partitions_keep_to_the_old_range() {
    for sector in SIZES {
        let m = mib(sector);
        let disk = moved(sector, 16 * m, 32 * m);
        let mut ed = grown(&disk);
        let old = last_usable_in(sector, 16 * m);
        let p: &Partition = ed.grow(g(2), None).unwrap();
        assert_eq!(p.last, old);
        written(&disk, &ed);
    }
}

/// A disk grown by no more than one array: the first sector of the new
/// backup array lands on the old copy, so a write cut after it leaves the
/// old table's backup bad as well as the disk grown (review r443, LOW 2).
/// Asked only for `Allow::grown`, the caller meets `BadBackup` until the
/// primary header lands, a second refusal; nothing is written unasked. A
/// disk grown by more leaves the old backup whole, so only `Grown` shows.
#[test]
fn a_cut_write_on_a_disk_grown_by_an_array_or_less_meets_two_refusals() {
    use EditError::{BadBackup, Grown};
    for sector in SIZES {
        let m = mib(sector);
        let es = entry_sectors(sector);
        for (by, first) in [(1, BadBackup), (es, BadBackup), (es + 1, Grown)] {
            let disk = moved(sector, 16 * m, 16 * m + by);
            let mut ed = grown(&disk);
            ed.delete(g(2)).unwrap();
            let lba0 = mbr(&disk);
            let writes = sectors_of(&ed.write().unwrap(), sector);
            let ask = |cut: &Sparse, allow| {
                let table = read(&mut cut.clone()).unwrap();
                Editor::allowing(table, &lba0, sector, disk.sectors, allow).err()
            };
            let mut cut = disk.clone();
            assert_eq!(ask(&cut, Allow::default()), Some(Grown), "grown by {by}");
            assert_eq!(ask(&cut, GROWN), None, "grown by {by}");
            // The first sector written is the new backup array's.
            cut.put(&writes[..1]);
            assert_eq!(ask(&cut, Allow::default()), Some(Grown), "grown by {by}");
            let want = (first == BadBackup).then_some(BadBackup);
            assert_eq!(ask(&cut, GROWN), want, "grown by {by}");
        }
    }
}
