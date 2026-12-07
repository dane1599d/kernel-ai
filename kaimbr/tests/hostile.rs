//! A hostile disk: every one of these is a named error or a refused partition,
//! with the rest of the table still read, and none loops or panics.

mod common;
use common::*;
use kaimbr::{Error, MAX_LOGICALS, Outcome, Table, Where, Why, read_table};

fn why(t: &Table) -> Vec<Why> {
    t.problems.iter().map(|p| p.why).collect()
}

fn starts(t: &Table) -> Vec<(u8, u64)> {
    t.partitions.iter().map(|p| (p.index, p.start)).collect()
}

/// An extended partition at 10 000 of 100 000 sectors on a 1 000 000 disk.
fn ext_disk() -> Disk {
    let mut d = Disk::new(512, 1_000_000);
    d.mbr(0, [E(0, 0x0F, 10_000, 100_000), NONE, NONE, NONE]);
    d
}

#[test]
fn an_ebr_chain_that_loops() {
    // An EBR that links to itself.
    let mut d = ext_disk();
    d.ebr(10_000, E(0, 0x83, 2, 100), E(0, 0x0F, 0, 1));
    let t = d.table();
    assert_eq!(why(&t), [Why::EbrLoop]);
    assert_eq!(t.problems[0].at, Where::Ebr(10_000));
    assert_eq!(
        starts(&t),
        [(5, 10_002)],
        "the logical before the loop is kept"
    );
    // Two that link to each other.
    let mut d = ext_disk();
    d.ebr(10_000, E(0, 0x83, 2, 100), E(0, 0x0F, 5_000, 1));
    d.ebr(15_000, E(0, 0x83, 2, 100), E(0, 0x0F, 0, 1));
    let t = d.table();
    assert_eq!(why(&t), [Why::EbrLoop]);
    assert_eq!(t.partitions.len(), 2);
    assert_eq!(d.reads.get(), 3, "the MBR and two EBRs, not more");
}

#[test]
fn an_ebr_chain_that_runs_backwards_or_leaves_the_extended_partition() {
    let mut d = ext_disk();
    d.ebr(10_000, E(0, 0x83, 2, 100), E(0, 0x0F, 10_000, 1));
    d.ebr(20_000, E(0, 0x83, 2, 100), E(0, 0x0F, 5_000, 1)); // to 15 000
    let t = d.table();
    assert_eq!(why(&t), [Why::EbrBackwards]);
    assert_eq!(t.partitions.len(), 2);
    // A link before the extended partition cannot be written (links are
    // relative to its start); a link at or past its end can.
    for rel in [100_000, 100_001, 0x7FFF_FFFF, 0xFFFF_FFFF] {
        let mut d = ext_disk();
        d.ebr(10_000, E(0, 0x83, 2, 100), E(0, 0x0F, rel, 1));
        let t = d.table();
        assert_eq!(why(&t), [Why::EbrOutside], "{rel:#x}");
        assert_eq!(t.partitions.len(), 1);
    }
    // The last sector of the extended partition is inside.
    let mut d = ext_disk();
    d.ebr(10_000, E(0, 0x83, 2, 100), E(0, 0x0F, 99_999, 1));
    d.ebr(109_999, NONE, NONE);
    assert!(d.table().problems.is_empty());
}

#[test]
fn an_ebr_chain_over_the_cap_stops_there() {
    let mut d = Disk::new(512, 10_000_000);
    d.mbr(0, [E(0, 0x0F, 10_000, 1_000_000), NONE, NONE, NONE]);
    for i in 0..400u32 {
        let at = 10_000 + 100 * u64::from(i);
        d.ebr(at, E(0, 0x83, 2, 50), E(0, 0x0F, 100 * (i + 1), 1));
    }
    let t = d.table();
    assert_eq!(t.partitions.len(), MAX_LOGICALS);
    assert_eq!(why(&t), [Why::EbrTooLong]);
    assert_eq!(d.reads.get(), 1 + MAX_LOGICALS, "reads stop at the cap");
    assert_eq!(MAX_LOGICALS, 128);
}

#[test]
fn partitions_that_overlap() {
    // Two primaries: the one that starts later is refused, whatever its slot.
    let mut d = Disk::new(512, 100_000);
    d.mbr(0, [E(0, 0x83, 500, 100), E(0, 0x83, 100, 1000), NONE, NONE]);
    let t = d.table();
    assert_eq!(starts(&t), [(2, 100)]);
    assert_eq!(
        (why(&t), t.problems[0].at),
        (vec![Why::Overlap], Where::Mbr(1))
    );
    // One inside another, and equal.
    let mut d = Disk::new(512, 100_000);
    d.mbr(
        0,
        [
            E(0, 0x83, 100, 1000),
            E(0, 0x83, 200, 10),
            E(0, 0x0B, 100, 1000),
            NONE,
        ],
    );
    assert_eq!(d.table().partitions.len(), 1);
    // Touching is not overlapping.
    let mut d = Disk::new(512, 100_000);
    d.mbr(0, [E(0, 0x83, 100, 100), E(0, 0x83, 200, 100), NONE, NONE]);
    assert_eq!(d.table().partitions.len(), 2);
    // A primary and the extended partition: the extended one loses its chain.
    let mut d = Disk::new(512, 1_000_000);
    d.mbr(
        0,
        [
            E(0, 0x83, 5_000, 20_000),
            E(0, 0x0F, 10_000, 100_000),
            NONE,
            NONE,
        ],
    );
    d.ebr(10_000, E(0, 0x83, 2, 100), NONE);
    let t = d.table();
    assert_eq!((t.extended, why(&t)), (None, vec![Why::Overlap]));
    assert_eq!(starts(&t), [(1, 5_000)]);
    assert_eq!(
        d.reads.get(),
        1,
        "an extended partition that is refused is not followed"
    );
}

#[test]
fn partitions_over_the_mbr_or_an_ebr_sector() {
    let mut d = Disk::new(512, 100_000);
    d.mbr(0, [E(0, 0x83, 0, 100), E(0, 0x83, 1, 100), NONE, NONE]);
    let t = d.table();
    assert_eq!(
        (why(&t), starts(&t)),
        (vec![Why::OverlapsMetadata], vec![(2, 1)])
    );
    // A logical that begins at its own EBR.
    let mut d = ext_disk();
    d.ebr(10_000, E(0, 0x83, 0, 100), NONE);
    let t = d.table();
    assert_eq!(
        (why(&t), t.partitions.len()),
        (vec![Why::OverlapsMetadata], 0)
    );
    // A logical that covers the next EBR.
    let mut d = ext_disk();
    d.ebr(10_000, E(0, 0x83, 2, 5_000), E(0, 0x0F, 2_000, 1));
    d.ebr(12_000, E(0, 0x83, 2, 100), NONE);
    let t = d.table();
    assert_eq!(why(&t), [Why::OverlapsMetadata]);
    assert_eq!(t.problems[0].at, Where::Ebr(10_000));
    assert_eq!(starts(&t), [(6, 12_002)]);
    // Logicals that overlap each other: the later one is refused.
    let mut d = ext_disk();
    d.ebr(10_000, E(0, 0x83, 2, 20_000), E(0, 0x0F, 25_000, 1));
    d.ebr(35_000, E(0, 0x83, 2, 100), NONE); // inside the first's 10 002..30 002? no
    assert!(d.table().problems.is_empty());
    let mut d = ext_disk();
    d.ebr(10_000, E(0, 0x83, 2, 30_000), E(0, 0x0F, 25_000, 1));
    d.ebr(35_000, E(0, 0x83, 2, 100), NONE); // 35 002 is inside 10 002..40 002
    let t = d.table();
    assert_eq!(
        why(&t),
        [Why::OverlapsMetadata],
        "it covers the EBR at 35 000 too"
    );
    assert_eq!(starts(&t), [(6, 35_002)]);
}

#[test]
fn logicals_outside_the_extended_partition() {
    // Starts inside and ends past its end; starts past it, on the disk.
    for (rel, len) in [(2, 100_000), (95_000, 20_000), (200_000, 100)] {
        let mut d = ext_disk();
        d.ebr(10_000, E(0, 0x83, rel, len), NONE);
        let t = d.table();
        assert_eq!(why(&t), [Why::LogicalOutside], "{rel}+{len}");
        assert!(t.partitions.is_empty());
    }
}

#[test]
fn starts_and_ends_past_the_disk() {
    let mut d = Disk::new(512, 1000);
    d.mbr(
        0,
        [
            E(0, 0x83, 1000, 10),
            E(0, 0x83, 999, 2),
            E(0, 0x83, 5000, 1),
            E(0, 0x83, 0xFFFF_FFFF, 0xFFFF_FFFF),
        ],
    );
    let t = d.table();
    assert!(t.partitions.is_empty());
    assert_eq!(why(&t), [Why::PastCapacity; 4]);
    // A logical past the end of the disk (the extended partition is not).
    let mut d = Disk::new(512, 20_000);
    d.mbr(0, [E(0, 0x0F, 10_000, 5_000), NONE, NONE, NONE]);
    d.ebr(10_000, E(0, 0x83, 2, 0xFFFF_FFF0), NONE);
    assert_eq!(why(&d.table()), [Why::PastCapacity]);
}

#[test]
fn zero_length_entries() {
    let mut d = Disk::new(512, 1000);
    d.mbr(
        0,
        [
            E(0, 0x83, 100, 0),
            E(0, 0x0C, 0, 0),
            E(0, 0, 100, 50),
            E(0x80, 0, 0, 0),
        ],
    );
    let t = d.table();
    // Types set with no length are refused; an empty type with leftovers is a
    // free slot, whatever else it says.
    assert_eq!(why(&t), [Why::ZeroLength, Why::ZeroLength]);
    assert!(t.partitions.is_empty());
    // The same in a logical slot, and a link of length 0 still links.
    let mut d = ext_disk();
    d.ebr(10_000, E(0, 0x83, 2, 0), E(0, 0x0F, 5_000, 0));
    d.ebr(15_000, E(0, 0x83, 2, 10), NONE);
    let t = d.table();
    assert_eq!(
        (why(&t), starts(&t)),
        (vec![Why::ZeroLength], vec![(6, 15_002)])
    );
}

#[test]
fn two_extended_partitions_and_one_nested_in_a_logical_slot() {
    let mut d = Disk::new(512, 1_000_000);
    d.mbr(
        0,
        [
            E(0, 0x05, 1_000, 10_000),
            E(0, 0x0F, 20_000, 10_000),
            NONE,
            NONE,
        ],
    );
    d.ebr(1_000, E(0, 0x83, 2, 100), NONE);
    d.ebr(20_000, E(0, 0x83, 2, 100), NONE);
    let t = d.table();
    assert_eq!(why(&t), [Why::SecondExtended]);
    assert_eq!(t.extended.unwrap().start, 1_000);
    assert_eq!(starts(&t), [(5, 1_002)]);
    assert_eq!(d.reads.get(), 2, "only the first is followed");
    // Even when the first is refused, the second stays refused.
    let mut d = Disk::new(512, 1_000);
    d.mbr(
        0,
        [E(0, 0x05, 5_000, 100), E(0, 0x0F, 100, 100), NONE, NONE],
    );
    let t = d.table();
    assert_eq!(why(&t), [Why::PastCapacity, Why::SecondExtended]);
    assert!(t.extended.is_none());
    // An extended type in the logical slot of an EBR stops the chain there.
    for ptype in [0x05, 0x0F, 0x85] {
        let mut d = ext_disk();
        d.ebr(10_000, E(0, 0x83, 2, 100), E(0, 0x0F, 5_000, 1));
        d.ebr(15_000, E(0, ptype, 2, 100), E(0, 0x0F, 5_000, 1));
        d.ebr(20_000, E(0, 0x83, 2, 100), NONE);
        let t = d.table();
        assert_eq!(why(&t), [Why::NestedExtended], "{ptype:#x}");
        assert_eq!(starts(&t), [(5, 10_002)]);
        assert_eq!(d.reads.get(), 3);
    }
    // A link entry that is not an extended type.
    let mut d = ext_disk();
    d.ebr(10_000, E(0, 0x83, 2, 100), E(0, 0x83, 5_000, 1));
    assert_eq!(why(&d.table()), [Why::BadLink]);
}

#[test]
fn a_missing_signature() {
    let d = Disk::new(512, 1000);
    assert_eq!(d.outcome().err(), Some(Error::NoSignature));
    // One byte wrong, either of the two.
    for at in [510, 511] {
        let mut d = Disk::new(512, 1000);
        d.mbr(0, [E(0, 0x83, 10, 10), NONE, NONE, NONE]);
        d.sectors.get_mut(&0).unwrap()[at] ^= 1;
        assert_eq!(d.outcome().err(), Some(Error::NoSignature), "{at}");
    }
    // An EBR without it ends the chain, keeping what came before.
    let mut d = ext_disk();
    d.ebr(10_000, E(0, 0x83, 2, 100), E(0, 0x0F, 5_000, 1));
    d.ebr_unsigned(15_000, E(0, 0x83, 2, 100), NONE);
    let t = d.table();
    assert_eq!(why(&t), [Why::EbrSignature]);
    assert_eq!(starts(&t), [(5, 10_002)]);
    // The same for a 4 KiB disk: the signature is at 510 of the sector.
    let mut d = Disk::new(4096, 1000);
    d.mbr(0, [E(0, 0x83, 10, 10), NONE, NONE, NONE]);
    d.sectors.get_mut(&0).unwrap()[4094] = 0x55;
    d.sectors.get_mut(&0).unwrap()[4095] = 0xAA;
    d.sectors.get_mut(&0).unwrap()[510] = 0;
    assert_eq!(d.outcome().err(), Some(Error::NoSignature));
}

#[test]
fn entries_that_should_be_empty_are_noted() {
    let mut d = ext_disk();
    d.ebr(10_000, E(0, 0x83, 2, 100), NONE);
    d.sectors.get_mut(&10_000).unwrap()[446 + 32 + 4] = 0x83;
    let t = d.table();
    assert_eq!(
        (why(&t), t.partitions.len()),
        (vec![Why::UnusedNotEmpty], 1)
    );
}

#[test]
fn a_protective_entry_that_does_not_start_at_sector_1() {
    for (start, len) in [(0, 100), (2, 100), (1, 0), (0xFFFF_FFFF, 1)] {
        let mut d = Disk::new(512, 1_000_000);
        d.mbr(0, [E(0, 0xEE, start, len), NONE, NONE, NONE]);
        assert_eq!(
            d.outcome().err(),
            Some(Error::OddProtective),
            "{start}+{len}"
        );
    }
}

#[test]
fn random_disks_never_loop_or_break_the_invariants() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let (mut with_chain, mut refused, mut gpt) = (0, 0, 0);
    for _ in 0..4000 {
        let cap = [200u64, 100_000, 1 << 33][rng.next() as usize % 3];
        let ss = if rng.next().is_multiple_of(2) {
            512
        } else {
            4096
        };
        let mut d = Disk::new(ss, cap);
        let pick = |rng: &mut Rng| -> u32 {
            // Small, round, boundary and wild values, so entries often touch.
            match rng.next() % 6 {
                0 => rng.next() as u32 % 50,
                1 => (rng.next() as u32 % 20) * 100,
                2 => cap.min(u32::MAX.into()) as u32 - (rng.next() as u32 % 3),
                3 => rng.next() as u32,
                _ => rng.next() as u32 % 5000,
            }
        };
        let types = [0x00, 0x83, 0x0C, 0x0F, 0x05, 0x85, 0x07, 0xEE];
        let ent = |rng: &mut Rng| {
            let flag = if rng.next().is_multiple_of(9) {
                rng.next() as u8
            } else {
                (rng.next() % 2) as u8 * 0x80
            };
            E(
                flag,
                types[rng.next() as usize % types.len()],
                pick(rng),
                pick(rng),
            )
        };
        d.mbr(
            rng.next() as u32,
            [ent(&mut rng), ent(&mut rng), ent(&mut rng), ent(&mut rng)],
        );
        for _ in 0..rng.next() % 12 {
            let lba = u64::from(pick(&mut rng)) % cap;
            let (l, k) = (ent(&mut rng), ent(&mut rng));
            if rng.next().is_multiple_of(12) {
                d.ebr_unsigned(lba, l, k);
            } else {
                d.ebr(lba, l, k);
            }
        }
        let mut read = vec![];
        let out = read_table(ss, cap, |l, b| {
            read.push(l);
            d.read(l, b)
        });
        assert!(read.len() <= 1 + MAX_LOGICALS, "{} reads", read.len());
        let t = match out {
            Ok(Outcome::Mbr(t)) => t,
            Ok(Outcome::Gpt(_)) => {
                gpt += 1;
                continue;
            }
            Err(_) => continue,
        };
        with_chain += usize::from(t.extended.is_some());
        refused += t.problems.len();
        let ps = &t.partitions;
        for p in ps {
            assert!(
                p.sectors > 0 && p.start > 0 && p.start < p.end() && p.end() <= cap,
                "{p:?}"
            );
            assert!(
                !read.iter().skip(1).any(|&e| e >= p.start && e < p.end()),
                "covers an EBR: {p:?}"
            );
            if p.logical {
                let e = t
                    .extended
                    .expect("a logical without its extended partition");
                assert!(
                    p.start >= e.start && p.end() <= e.end(),
                    "{p:?} outside {e:?}"
                );
            }
        }
        for (i, a) in ps.iter().enumerate() {
            for b in &ps[i + 1..] {
                assert!(
                    a.end() <= b.start || b.end() <= a.start,
                    "{a:?} overlaps {b:?}"
                );
            }
        }
        if let Some(e) = t.extended {
            for p in ps.iter().filter(|p| !p.logical) {
                assert!(
                    p.end() <= e.start || e.end() <= p.start,
                    "{p:?} overlaps {e:?}"
                );
            }
        }
    }
    assert!(
        with_chain > 200 && refused > 2000 && gpt >= 1,
        "{with_chain} {refused} {gpt}"
    );
}
