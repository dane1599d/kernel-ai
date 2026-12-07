//! Tables as a host reads them: built MBRs, extended chains, protective and
//! hybrid MBRs, 4 KiB sectors.

mod common;
use common::*;
use kaimbr::{Error, GptReason, Kind, Outcome, Reader, Step, Where, Why};

#[test]
fn one_fat32_partition_at_2048() {
    let mut d = Disk::new(512, 4_000_000);
    d.mbr(
        0xDEAD_BEEF,
        [E(ACTIVE, 0x0C, 2048, 1_000_000), NONE, NONE, NONE],
    );
    let t = d.table();
    assert_eq!(t.disk_signature, 0xDEAD_BEEF);
    assert!(t.problems.is_empty() && t.extended.is_none());
    assert_eq!(t.partitions.len(), 1);
    let p = t.partitions[0];
    assert_eq!(
        (p.index, p.start, p.sectors, p.ptype),
        (1, 2048, 1_000_000, 0x0C)
    );
    assert_eq!((p.kind, p.active, p.logical), (Kind::Fat32, true, false));
    assert_eq!(p.end(), 1_002_048);
}

#[test]
fn four_primaries_of_every_kind() {
    let mut d = Disk::new(512, 1_000_000);
    d.mbr(
        1,
        [
            E(0, 0x01, 63, 2880),
            E(0, 0x06, 10_000, 40_000),
            E(ACTIVE, 0x07, 100_000, 300_000),
            E(0, 0x83, 500_000, 100_000),
        ],
    );
    let t = d.table();
    let got: Vec<_> = t
        .partitions
        .iter()
        .map(|p| (p.index, p.kind, p.active))
        .collect();
    assert_eq!(
        got,
        [
            (1, Kind::Fat12, false),
            (2, Kind::Fat16, false),
            (3, Kind::ExFatOrNtfs, true),
            (4, Kind::Linux, false),
        ]
    );
    assert!(t.problems.is_empty());
    // The other type bytes.
    for (ptype, kind) in [
        (0x04, Kind::Fat16),
        (0x0E, Kind::Fat16),
        (0x0B, Kind::Fat32),
        (0xEF, Kind::EfiSystem),
        (0x82, Kind::Linux),
        (0x8E, Kind::Linux),
        (0xFD, Kind::Linux),
        (0x1B, Kind::Other),
        (0xA5, Kind::Other),
    ] {
        assert_eq!(kaimbr::kind_of(ptype), kind, "{ptype:#x}");
    }
}

/// An extended partition at 10 000 (100 000 sectors) holding three logicals.
fn chained(ext_type: u8, ss: usize) -> Disk {
    let mut d = Disk::new(ss, 1_000_000);
    d.mbr(
        7,
        [
            E(ACTIVE, 0x0B, 2048, 5_000),
            E(0, ext_type, 10_000, 100_000),
            NONE,
            NONE,
        ],
    );
    // Each EBR's logical starts 2048 after the EBR; each link is relative to
    // the extended partition's start.
    d.ebr(10_000, E(0, 0x83, 2048, 8_000), E(0, ext_type, 12_000, 1));
    d.ebr(22_000, E(0, 0x06, 2048, 9_000), E(0, ext_type, 40_000, 1));
    d.ebr(50_000, E(ACTIVE, 0x0C, 2048, 20_000), NONE);
    d
}

#[test]
fn an_extended_chain_with_three_logicals() {
    for ext_type in [0x05, 0x0F, 0x85] {
        let t = chained(ext_type, 512).table();
        assert!(t.problems.is_empty(), "{ext_type:#x}: {:?}", t.problems);
        let ext = t.extended.unwrap();
        assert_eq!(
            (ext.start, ext.sectors, ext.ptype, ext.index),
            (10_000, 100_000, ext_type, 2)
        );
        let got: Vec<_> = t
            .partitions
            .iter()
            .map(|p| (p.index, p.start, p.sectors, p.kind, p.logical))
            .collect();
        assert_eq!(
            got,
            [
                (1, 2048, 5_000, Kind::Fat32, false),
                (5, 12_048, 8_000, Kind::Linux, true),
                (6, 24_048, 9_000, Kind::Fat16, true),
                (7, 52_048, 20_000, Kind::Fat32, true),
            ]
        );
        assert!(t.partitions[3].active);
    }
}

#[test]
fn the_reader_asks_for_the_mbr_then_each_ebr_in_turn() {
    let d = chained(0x0F, 512);
    let mut r = Reader::new(512, d.cap).unwrap();
    let mut asked = vec![];
    let mut buf = vec![0u8; 512];
    let out = loop {
        let lba = r.want().unwrap();
        asked.push(lba);
        d.read(lba, &mut buf);
        match r.feed(&buf).unwrap() {
            Step::Read(n) => assert_eq!(Some(n), r.want()),
            Step::Done(o) => break o,
        }
    };
    assert_eq!(asked, [0, 10_000, 22_000, 50_000]);
    assert!(matches!(out, Outcome::Mbr(_)));
    assert_eq!(r.want(), None);
    assert_eq!(r.feed(&buf), Err(Error::Finished));
}

#[test]
fn a_first_ebr_with_no_logical_still_links_on() {
    let mut d = Disk::new(512, 1_000_000);
    d.mbr(0, [E(0, 0x0F, 10_000, 100_000), NONE, NONE, NONE]);
    d.ebr(10_000, NONE, E(0, 0x0F, 5_000, 1));
    d.ebr(15_000, E(0, 0x83, 2048, 4_000), NONE);
    let t = d.table();
    assert!(t.problems.is_empty());
    assert_eq!(t.partitions.len(), 1);
    // Numbered by its place in the chain among the entries that exist.
    assert_eq!((t.partitions[0].index, t.partitions[0].start), (5, 17_048));
}

#[test]
fn an_empty_table_and_the_edges_of_the_disk() {
    let mut d = Disk::new(512, 100);
    d.mbr(0, [NONE; 4]);
    let t = d.table();
    assert!(t.partitions.is_empty() && t.problems.is_empty());
    // A partition that ends exactly at the end of the disk is fine; one sector
    // more is not.
    let mut d = Disk::new(512, 100);
    d.mbr(0, [E(0, 0x83, 1, 99), E(0, 0x83, 0, 0), NONE, NONE]);
    assert_eq!(d.table().partitions[0].end(), 100);
    let mut d = Disk::new(512, 100);
    d.mbr(0, [E(0, 0x83, 1, 100), NONE, NONE, NONE]);
    let t = d.table();
    assert!(t.partitions.is_empty());
    assert_eq!(t.problems[0].why, Why::PastCapacity);
    assert_eq!(t.problems[0].at, Where::Mbr(1));
}

#[test]
fn a_huge_disk_does_not_wrap() {
    // Start and length are 32 bits; the sum is made in 64 bits and compared
    // with the capacity, not wrapped.
    let mut d = Disk::new(512, u64::MAX);
    d.mbr(0, [E(0, 0x83, 0xFFFF_FFF0, 0x100), NONE, NONE, NONE]);
    let p = d.table().partitions[0];
    assert_eq!((p.start, p.end()), (0xFFFF_FFF0, 0x1_0000_00F0));
    let mut d = Disk::new(512, 1 << 32);
    d.mbr(0, [E(0, 0x83, 0xFFFF_FFF0, 0x100), NONE, NONE, NONE]);
    let t = d.table();
    assert!(t.partitions.is_empty());
    assert_eq!(t.problems[0].why, Why::PastCapacity);
}

#[test]
fn protective_and_hybrid_mbrs_send_the_caller_to_the_gpt() {
    let mut d = Disk::new(512, 1_000_000);
    d.mbr(0, [E(0, 0xEE, 1, 999_999), NONE, NONE, NONE]);
    assert_eq!(d.outcome().unwrap(), Outcome::Gpt(GptReason::Protective));
    // A shorter one, as a disk over 2 TiB has (the size is capped).
    d.mbr(0, [E(0, 0xEE, 1, 0xFFFF_FFFF), NONE, NONE, NONE]);
    assert_eq!(d.outcome().unwrap(), Outcome::Gpt(GptReason::Protective));
    // In any slot.
    d.mbr(0, [NONE, NONE, E(0, 0xEE, 1, 999_999), NONE]);
    assert_eq!(d.outcome().unwrap(), Outcome::Gpt(GptReason::Protective));
    // Hybrid: the other entries are not trusted, and not returned.
    d.mbr(
        0,
        [
            E(0, 0xEE, 1, 2047),
            E(ACTIVE, 0x0C, 2048, 100_000),
            E(0, 0x83, 200_000, 1000),
            NONE,
        ],
    );
    assert_eq!(d.outcome().unwrap(), Outcome::Gpt(GptReason::Hybrid));
    // Two 0xEE entries are not a protective MBR either.
    d.mbr(0, [E(0, 0xEE, 1, 100), E(0, 0xEE, 1, 100), NONE, NONE]);
    assert_eq!(d.outcome().unwrap(), Outcome::Gpt(GptReason::Hybrid));
}

#[test]
fn disks_of_4096_octet_sectors() {
    // The signature is at 510 of the first sector, whatever its size; LBAs
    // count 4 KiB sectors.
    let mut d = Disk::new(4096, 10_000_000);
    d.mbr(
        9,
        [
            E(ACTIVE, 0x0C, 256, 100_000),
            E(0, 0x0F, 200_000, 100_000),
            NONE,
            NONE,
        ],
    );
    d.ebr(200_000, E(0, 0x83, 256, 5_000), E(0, 0x0F, 50_000, 1));
    d.ebr(250_000, E(0, 0x07, 256, 5_000), NONE);
    let t = d.table();
    assert!(t.problems.is_empty());
    let got: Vec<_> = t.partitions.iter().map(|p| (p.start, p.sectors)).collect();
    assert_eq!(got, [(256, 100_000), (200_256, 5_000), (250_256, 5_000)]);
    // A 512-octet sector for a 4096 disk, or the reverse, is refused.
    let mut r = Reader::new(4096, 100).unwrap();
    assert_eq!(r.feed(&[0u8; 512]), Err(Error::SectorLen));
    let mut r = Reader::new(512, 100).unwrap();
    assert_eq!(r.feed(&[0u8; 4096]), Err(Error::SectorLen));
    for bad in [0, 1, 511, 513, 1024, 2048, 8192] {
        assert_eq!(
            Reader::new(bad, 100).err(),
            Some(Error::SectorSize),
            "{bad}"
        );
    }
    assert_eq!(Reader::new(512, 0).err(), Some(Error::NoCapacity));
}

#[test]
fn a_read_that_fails_is_an_error_and_so_is_a_missing_signature() {
    let mut d = Disk::new(512, 100_000);
    d.mbr(0, [E(0, 0x0F, 10_000, 50_000), NONE, NONE, NONE]);
    d.cap = 10_000; // the EBR's sector is past the end the reader is told of
    let r = kaimbr::read_table(512, 100_000, |l, b| l == 0 && d.read(0, b));
    assert_eq!(r.err(), Some(Error::ReadFailed(10_000)));
    let d = Disk::new(512, 100); // all zeros
    assert_eq!(d.outcome().err(), Some(Error::NoSignature));
}

#[test]
fn the_active_flag_is_zero_or_0x80() {
    let mut d = Disk::new(512, 100_000);
    d.mbr(
        0,
        [
            E(0x80, 0x83, 10, 10),
            E(0x00, 0x83, 100, 10),
            E(0x01, 0x83, 200, 10),
            E(0xFF, 0x83, 300, 10),
        ],
    );
    let t = d.table();
    let got: Vec<_> = t.partitions.iter().map(|p| (p.index, p.active)).collect();
    assert_eq!(got, [(1, true), (2, false)]);
    assert_eq!(t.problems.len(), 2);
    assert!(t.problems.iter().all(|p| p.why == Why::BadFlag));
}
