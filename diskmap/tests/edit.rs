//! The editor (P6 plan H-1): free extents on 1 MiB boundaries, partitions
//! added, deleted and grown, and every edited table written through diskmap's
//! writer and read back by its reader from both copies (`common::written`).

mod common;
#[path = "../../testkit/hostile.rs"]
mod hostile;

use common::*;
use diskmap::{
    Add, EditError, Editor, Extent, Guid, KAI_A_TYPE, KAI_CACHE_TYPE, KAI_DATA_TYPE, Place,
    entry_sectors, last_usable_in, read,
};
use hostile::XorShift;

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
        let n = units("last");
        ed.add(part(g(4), &n, Place::Largest, Some(2 * m))).unwrap();
        let back = check_both(&written(&disk, &ed));
        let order: Vec<Guid> = back.partitions.iter().map(|p| p.guid).collect();
        assert_eq!(order, [g(1), g(3), g(4)], "packed in the table's order");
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

/// Random adds, deletes and grows, valid and not: each refused one changes
/// nothing, and after each accepted one the table keeps its promises and
/// reads back as edited from either copy.
#[test]
fn random_edits_keep_every_promise() {
    for sector in SIZES {
        let m = mib(sector);
        let mut rng = XorShift::new(0x5e9 + sector as u64);
        let mut disk = made(sector, 48 * m, &[]);
        let mut ed = editor(&disk);
        let lu = last_usable_in(sector, 48 * m);
        let mut next = 100;
        let (mut ok, mut refusals) = (0, 0);
        for step in 0..600 {
            let parts = ed.table().partitions.clone();
            let known = |rng: &mut XorShift| match parts.len() {
                0 => g(1),
                n => parts[rng.below(n)].guid,
            };
            let guid = match rng.below(8) {
                0 => known(&mut rng),
                1 => Guid::default(),
                _ => {
                    next += 1;
                    g(next)
                }
            };
            let name: Vec<u16> = (0..rng.below(40))
                .map(|_| match rng.below(30) {
                    0 => 0xD800,
                    1 => 0,
                    _ => 0x61 + rng.below(26) as u16,
                })
                .collect();
            let lba = |rng: &mut XorShift| rng.next() % (lu + 2 * m);
            let size = |rng: &mut XorShift| match rng.below(3) {
                0 => None,
                _ => Some(rng.next() % (3 * m)),
            };
            let before = ed.clone();
            let result = match rng.below(4) {
                0 | 1 => {
                    let place = match rng.below(2) {
                        0 => Place::Largest,
                        _ => {
                            let first = lba(&mut rng);
                            Place::In(Extent {
                                first,
                                last: first + rng.next() % (4 * m),
                            })
                        }
                    };
                    let kind = match rng.below(10) {
                        0 => Guid::default(),
                        _ => KAI_DATA_TYPE,
                    };
                    let sectors = size(&mut rng);
                    ed.add(Add {
                        kind,
                        ..part(guid, &name, place, sectors)
                    })
                    .map(|_| ())
                }
                2 => ed.delete(known(&mut rng)).map(|_| ()),
                _ => {
                    let sectors = size(&mut rng);
                    ed.grow(known(&mut rng), sectors).map(|_| ())
                }
            };
            match result {
                Err(_) => {
                    refusals += 1;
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
        // What the last write left reads as the editor holds it.
        let table = read(&mut disk.clone()).unwrap();
        assert_eq!(table.partitions, ed.table().partitions);
        assert!(Editor::new(table, sector, 48 * m).is_ok());
    }
}
