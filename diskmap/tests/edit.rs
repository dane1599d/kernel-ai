//! The editor (P6 plan H-1): free extents on 1 MiB boundaries, partitions
//! added, deleted and grown, and every edited table written through diskmap's
//! writer and read back by its reader from both copies (`common::written`).
//! The random edits are checked against a model that keeps who holds each
//! sector (`oracle.rs`).

mod common;
#[path = "../../testkit/hostile.rs"]
mod hostile;
#[path = "edit/oracle.rs"]
mod oracle;

use common::*;
use diskmap::{
    Add, EditError, Editor, Extent, Guid, KAI_A_TYPE, KAI_CACHE_TYPE, KAI_DATA_TYPE, Place,
    entry_sectors, last_usable_in, read,
};
use hostile::XorShift;
use oracle::Oracle;

const SIZES: [usize; 2] = [512, 4096];

/// A disk of 64 MiB with three partitions, the first two off any 1 MiB
/// boundary.
fn three(sector: usize) -> Sparse {
    let m = mib(sector);
    let lu = last_usable_in(sector, 64 * m);
    made(
        sector,
        64 * m,
        &[
            (KAI_DATA_TYPE, g(1), m / 2, m + 9, "one"),
            (KAI_A_TYPE, g(2), 3 * m - 5, 5 * m + 1, "two"),
            (KAI_CACHE_TYPE, g(3), 9 * m, lu - 100, "three"),
        ],
    )
}

#[test]
fn an_unedited_write_is_the_disk_byte_for_byte() {
    for sector in SIZES {
        let disk = three(sector);
        let ed = editor(&disk);
        let writes = ed.write().unwrap();
        let last = disk.sectors - 1;
        let lbas: Vec<u64> = writes.iter().map(|(lba, _)| *lba).collect();
        assert_eq!(lbas, [1, 2, last - entry_sectors(sector), last]);
        assert_eq!(written(&disk, &ed), disk);
    }
}

#[test]
fn free_extents_start_on_1_mib_boundaries() {
    for sector in SIZES {
        let m = mib(sector);
        let lu = last_usable_in(sector, 64 * m);
        let ed = editor(&three(sector));
        // Before `one`: from the first usable LBA, with no boundary in it.
        // Between `one` and `two`: from 2 MiB. Between `two` and `three`: from
        // 6 MiB. After `three`: none, its 100 sectors have no boundary.
        assert_eq!(
            ed.free(),
            [
                Extent {
                    first: 2 * m,
                    last: 3 * m - 6
                },
                Extent {
                    first: 6 * m,
                    last: 9 * m - 1
                },
            ]
        );
        assert_eq!(ed.free()[1].sectors(), 3 * m);
        // An empty table: one extent, from 1 MiB to the last usable LBA.
        let ed = editor(&made(sector, 64 * m, &[]));
        assert_eq!(ed.free(), [Extent { first: m, last: lu }]);
    }
}

#[test]
fn adds_go_where_asked_and_are_aligned() {
    for sector in SIZES {
        let m = mib(sector);
        let disk = three(sector);
        let mut ed = editor(&disk);
        let n = units("new");
        // The largest extent is 6 MiB..9 MiB.
        let p = ed.add(part(g(10), &n, Place::Largest, Some(m))).unwrap();
        assert_eq!((p.first, p.last), (6 * m, 7 * m - 1));
        assert_eq!(
            (p.kind, p.guid, p.name.as_str()),
            (KAI_DATA_TYPE, g(10), "new")
        );
        let disk = written(&disk, &ed);
        // Inside an extent given off a boundary: from its first boundary, or
        // refused when no boundary is left in it.
        let at = Extent {
            first: 7 * m + 3,
            last: 9 * m - 1,
        };
        let p = ed.add(part(g(11), &n, Place::In(at), None)).unwrap();
        assert_eq!((p.first, p.last), (8 * m, 9 * m - 1));
        let disk = written(&disk, &ed);
        let at = Extent {
            first: 7 * m + 3,
            last: 8 * m - 1,
        };
        let why = refused(&mut ed, |e| {
            e.add(part(g(12), &n, Place::In(at), None)).map(|_| ())
        });
        assert_eq!(why, EditError::NoSpace);
        written(&disk, &ed);
        // Of two equal extents, the first.
        let lu = last_usable_in(sector, 64 * m);
        let disk = made(
            sector,
            64 * m,
            &[
                (KAI_DATA_TYPE, g(1), m, 2 * m - 1, "x"),
                (KAI_DATA_TYPE, g(2), 3 * m, 4 * m - 1, "y"),
                (KAI_DATA_TYPE, g(3), 5 * m, lu, "z"),
            ],
        );
        let mut ed = editor(&disk);
        assert_eq!(ed.free().len(), 2);
        assert_eq!(ed.free()[0].sectors(), ed.free()[1].sectors());
        let p = ed.add(part(g(4), &n, Place::Largest, None)).unwrap();
        assert_eq!((p.first, p.last), (2 * m, 3 * m - 1));
        written(&disk, &ed);
    }
}

#[test]
fn a_delete_frees_its_sectors_and_keeps_the_others_order() {
    for sector in SIZES {
        let m = mib(sector);
        let disk = three(sector);
        let mut ed = editor(&disk);
        let two = ed.delete(g(2)).unwrap();
        assert_eq!((two.guid, two.name.as_str()), (g(2), "two"));
        // `one` ends at 1 MiB+9 and `three` starts at 9 MiB.
        assert_eq!(
            ed.free(),
            [Extent {
                first: 2 * m,
                last: 9 * m - 1
            }]
        );
        // `two`'s entry is left empty, and `three` keeps its own.
        let back = check_both(&written(&disk, &ed));
        let entries: Vec<(u32, Guid)> = back.partitions.iter().map(|p| (p.index, p.guid)).collect();
        assert_eq!(entries, [(0, g(1)), (2, g(3))]);
        let n = units("last");
        ed.add(part(g(4), &n, Place::Largest, Some(2 * m))).unwrap();
        let back = check_both(&written(&disk, &ed));
        let entries: Vec<(u32, Guid)> = back.partitions.iter().map(|p| (p.index, p.guid)).collect();
        // Review r425 (MEDIUM 4): numbers stay, so the new partition takes
        // the lowest free entry, the one `two` left, not one after `three`.
        assert_eq!(
            entries,
            [(0, g(1)), (1, g(4)), (2, g(3))],
            "the lowest free entry"
        );
        assert_eq!(ed.delete(g(2)).unwrap_err(), EditError::NoPartition);
    }
}

#[test]
fn a_grow_takes_the_free_space_right_after() {
    for sector in SIZES {
        let m = mib(sector);
        let disk = three(sector);
        let mut ed = editor(&disk);
        // `one` to the sector before `two`.
        let p = ed.grow(g(1), None).unwrap();
        assert_eq!((p.first, p.last), (m / 2, 3 * m - 6));
        assert_eq!(
            refused(&mut ed, |e| e.grow(g(1), None).map(|_| ())),
            EditError::NoSpace
        );
        let disk = written(&disk, &ed);
        // `two` to exactly 2 MiB more, then to the sector before `three`.
        let now = ed.table().partitions[1].sectors();
        let len = ed.grow(g(2), Some(now + 2 * m)).unwrap().sectors();
        assert_eq!(ed.table().partitions[1].last, 7 * m + 1);
        let p = ed.grow(g(2), Some(len)).unwrap();
        assert_eq!(p.last, 7 * m + 1, "the same size changes nothing");
        let p = ed.grow(g(2), None).unwrap();
        assert_eq!(p.last, 9 * m - 1);
        written(&disk, &ed);
    }
}

/// How one run of random edits draws them (review rc290, LOW 3: rarer bad
/// name units and fewer deletes, so tables hold tens of partitions, and a
/// run that fills the table).
struct Mix {
    /// The disk's size in MiB, and the edits made on it.
    mib: u64,
    steps: usize,
    /// Of every 20 edits, how many are adds and how many deletes; the rest
    /// are grows.
    adds: usize,
    deletes: usize,
    /// Of every 4 adds, how many go into the largest free extent; the rest
    /// go into an extent drawn at random.
    largest: usize,
    /// An add into the largest extent is given all of it only once the
    /// table has this many partitions: before, that would take most of the
    /// disk in one partition and keep the table from filling.
    whole_from: usize,
    /// The most partitions the table must hold at some step: 128 means an
    /// add is refused as `Full` at least once.
    most: usize,
}

/// Every kind of edit on a small disk: refusals of every kind, and tens of
/// partitions.
const CHURN: Mix = Mix {
    mib: 48,
    steps: 600,
    adds: 14,
    deletes: 2,
    largest: 2,
    whole_from: 0,
    most: 20,
};

/// Mostly adds, on a disk with room for more than 128 1 MiB boundaries: the
/// table fills its 128 entries, and an add is refused until a delete.
const FILL: Mix = Mix {
    mib: 160,
    steps: 800,
    adds: 16,
    deletes: 2,
    largest: 3,
    whole_from: 120,
    most: 128,
};

/// Random adds, deletes and grows, valid and not: each refused one changes
/// nothing, and after each accepted one the table keeps its promises and
/// reads back as edited from either copy. Each answer, refusals included, is
/// the one a model that keeps who holds each sector gives (`oracle.rs`): the
/// free extents before each edit, each add's entry and range, each delete's,
/// each grow's end, and each refusal's reason.
#[test]
fn random_edits_keep_every_promise() {
    for sector in SIZES {
        random_edits(sector, &CHURN);
    }
}

/// The same, until the table is full and after.
#[test]
fn random_edits_fill_the_table() {
    for sector in SIZES {
        random_edits(sector, &FILL);
    }
}

fn random_edits(sector: usize, mix: &Mix) {
    let m = mib(sector);
    let sectors = mix.mib * m;
    let mut rng = XorShift::new(0x5e9 + sector as u64);
    let mut disk = made(sector, sectors, &[]);
    let mut ed = editor(&disk);
    let lu = last_usable_in(sector, sectors);
    let mut model = Oracle::new(m, ed.table().first_usable, lu);
    let mut next = 100;
    let (mut ok, mut refusals, mut most, mut full) = (0, 0, 0, 0);
    for step in 0..mix.steps {
        assert_eq!(ed.free(), model.free(), "step {step}");
        let parts = ed.table().partitions.clone();
        most = most.max(parts.len());
        let known = |rng: &mut XorShift| match parts.len() {
            0 => g(1),
            n => parts[rng.below(n)].guid,
        };
        let guid = match rng.below(16) {
            0 => known(&mut rng),
            1 => Guid::default(),
            _ => {
                next += 1;
                g(next)
            }
        };
        // A lone surrogate or a NUL now and then, but most names are good,
        // so most adds get as far as their place.
        let name: Vec<u16> = (0..rng.below(40))
            .map(|_| match rng.below(500) {
                0 => 0xD800,
                1 => 0,
                _ => 0x61 + rng.below(26) as u16,
            })
            .collect();
        let lba = |rng: &mut XorShift| rng.next() % (lu + 2 * m);
        // Some lengths end a partition that starts on a boundary on the
        // next one's first LBA, or make it a sector or two: the edges a
        // range off by one is wrong at. Most fit in 1 MiB, so a table fills.
        let size = |rng: &mut XorShift| match rng.below(8) {
            0 => None,
            1 => Some(1 + rng.below(3) as u64 * m),
            2 => Some(1 + rng.below(2) as u64),
            3 => Some(rng.next() % (3 * m)),
            _ => Some(1 + rng.next() % m),
        };
        let before = ed.clone();
        let edit = rng.below(20);
        let result = if edit < mix.adds {
            let largest = rng.below(4) < mix.largest;
            let place = match largest {
                true => Place::Largest,
                false => {
                    let first = lba(&mut rng);
                    Place::In(Extent {
                        first,
                        last: first + rng.next() % (4 * m),
                    })
                }
            };
            // Now and then a type that is a partition's unique GUID.
            let kind = match rng.below(10) {
                0 => Guid::default(),
                1 => known(&mut rng),
                _ => KAI_DATA_TYPE,
            };
            let sectors = match size(&mut rng) {
                None if largest && parts.len() < mix.whole_from => Some(1 + rng.next() % m),
                n => n,
            };
            let add = Add {
                kind,
                ..part(guid, &name, place, sectors)
            };
            let got = ed.add(add).map(|p| (p.index, p.first, p.last));
            assert_eq!(got, model.add(&add), "step {step}: {add:?}");
            got.map(|_| ())
        } else if edit < mix.adds + mix.deletes {
            let guid = known(&mut rng);
            let got = ed.delete(guid).map(|p| (p.index, p.first, p.last));
            assert_eq!(got, model.delete(guid), "step {step}");
            got.map(|_| ())
        } else {
            let sectors = size(&mut rng);
            let guid = known(&mut rng);
            let got = ed.grow(guid, sectors).map(|p| p.last);
            assert_eq!(got, model.grow(guid, sectors), "step {step}");
            got.map(|_| ())
        };
        let held: Vec<(u32, Guid, u64, u64)> = model
            .parts
            .iter()
            .map(|p| (p.index, p.guid, p.first, p.last))
            .collect();
        let have: Vec<(u32, Guid, u64, u64)> = ed
            .table()
            .partitions
            .iter()
            .map(|p| (p.index, p.guid, p.first, p.last))
            .collect();
        assert_eq!(have, held, "step {step}");
        match result {
            Err(why) => {
                refusals += 1;
                full += usize::from(why == EditError::Full);
                assert_eq!(ed, before, "step {step}");
            }
            Ok(()) => {
                ok += 1;
                let t = ed.table();
                assert!(t.partitions.len() <= 128);
                for (i, p) in t.partitions.iter().enumerate() {
                    assert!(t.first_usable <= p.first && p.first <= p.last && p.last <= lu);
                    for q in &t.partitions[i + 1..] {
                        assert!(p.last < q.first || q.last < p.first, "step {step}");
                    }
                }
                disk = written(&disk, &ed);
            }
        }
    }
    assert!(
        ok > 100 && refusals > 100,
        "{ok} accepted, {refusals} refused"
    );
    assert!(most >= mix.most, "{most} partitions at most");
    assert_eq!(full > 0, mix.most == 128, "{full} adds refused as full");
    // What the last write left reads as the editor holds it.
    let table = read(&mut disk.clone()).unwrap();
    assert_eq!(table.partitions, ed.table().partitions);
    assert!(Editor::new(table, &mbr(&disk), sector, sectors).is_ok());
}

/// A partition ending on a 1 MiB boundary: the free run after it starts on
/// the sector after its end, so its first boundary is the next one, not the
/// partition's own last LBA.
#[test]
fn a_free_run_starts_after_a_partition_s_last_lba() {
    for sector in SIZES {
        let m = mib(sector);
        let lu = last_usable_in(sector, 16 * m);
        let disk = made(sector, 16 * m, &[(KAI_DATA_TYPE, g(1), m, 2 * m, "on")]);
        let mut ed = editor(&disk);
        assert_eq!(
            ed.free(),
            [Extent {
                first: 3 * m,
                last: lu
            }]
        );
        let n = units("next");
        let p = ed.add(part(g(2), &n, Place::Largest, Some(m))).unwrap();
        assert_eq!((p.first, p.last), (3 * m, 4 * m - 1));
        written(&disk, &ed);
    }
}

/// A one-sector partition grows to the next one: its own first LBA is not
/// the next partition's.
#[test]
fn a_one_sector_partition_grows_to_the_next() {
    for sector in SIZES {
        let m = mib(sector);
        let disk = made(
            sector,
            16 * m,
            &[
                (KAI_DATA_TYPE, g(1), m, m, "one"),
                (KAI_CACHE_TYPE, g(2), 3 * m, 4 * m - 1, "next"),
            ],
        );
        let mut ed = editor(&disk);
        let p = ed.grow(g(1), None).unwrap();
        assert_eq!((p.first, p.last, p.sectors()), (m, 3 * m - 1, 2 * m));
        written(&disk, &ed);
    }
}

/// Deleting the first of three leaves the other two in entry order, in
/// their own entries.
#[test]
fn deleting_the_first_of_three_keeps_the_order() {
    for sector in SIZES {
        let disk = three(sector);
        let mut ed = editor(&disk);
        assert_eq!(ed.delete(g(1)).unwrap().index, 0);
        let left: Vec<(u32, Guid)> = ed
            .table()
            .partitions
            .iter()
            .map(|p| (p.index, p.guid))
            .collect();
        assert_eq!(left, [(1, g(2)), (2, g(3))]);
        let back = check_both(&written(&disk, &ed));
        assert_eq!(back.partitions, ed.table().partitions);
    }
}

/// A new partition's type is no unique GUID on the disk: not a partition's,
/// and not the disk's (review r425, LOW 5: the check ran one way only).
#[test]
fn a_type_that_is_a_unique_guid_is_refused() {
    for sector in SIZES {
        let disk = three(sector);
        let mut ed = editor(&disk);
        let n = units("t");
        for kind in [g(2), DISK] {
            let add = Add {
                kind,
                ..part(g(9), &n, Place::Largest, None)
            };
            assert_eq!(
                refused(&mut ed, |e| e.add(add).map(|_| ())),
                EditError::NotUnique,
                "{kind:?}"
            );
        }
        written(&disk, &ed);
    }
}
