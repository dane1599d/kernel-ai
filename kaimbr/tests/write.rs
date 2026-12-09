//! The one-partition MBR, read back by this crate's own reader every time.

use kaimbr::{
    DEFAULT_ALIGNMENT, Error, Kind, MAX_DISK_BYTES, Outcome, Spec, Table, WriteError, read_table,
    write_mbr,
};

/// The table the reader finds on a disk whose sector 0 is `sector`.
fn read_back(sector: &[u8], ss: usize, cap: u64) -> Result<Outcome, Error> {
    read_table(ss, cap, |lba, buf| {
        if lba >= cap {
            return false;
        }
        if lba == 0 {
            buf.copy_from_slice(sector);
        } else {
            buf.fill(0);
        }
        true
    })
}

fn table(sector: &[u8], ss: usize, cap: u64) -> Table {
    match read_back(sector, ss, cap).unwrap() {
        Outcome::Mbr(t) => t,
        o => panic!("not an MBR: {o:?}"),
    }
}

fn err(spec: Spec) -> WriteError {
    write_mbr(&spec).unwrap_err()
}

#[test]
fn a_fat32_partition_at_one_mib_is_read_back_as_written() {
    let spec = Spec::new(512, 8_000_000, 0xDEAD_BEEF);
    let m = write_mbr(&spec).unwrap();
    assert_eq!(m.sector.len(), 512);
    assert!(!m.signature_is_zero);
    let t = table(&m.sector, 512, 8_000_000);
    assert_eq!(t.disk_signature, 0xDEAD_BEEF);
    assert!(t.problems.is_empty() && t.extended.is_none());
    assert_eq!(t.partitions, [m.partition]);
    let p = t.partitions[0];
    assert_eq!(
        (p.index, p.start, p.sectors, p.ptype),
        (1, 2048, 8_000_000 - 2048, 0x0C)
    );
    assert_eq!((p.kind, p.active, p.logical), (Kind::Fat32, false, false));
    assert_eq!(p.end(), 8_000_000, "to the end of the disk");
}

#[test]
fn the_sector_is_the_form_the_row_asks_for() {
    let spec = Spec {
        active: true,
        ..Spec::new(512, 100_000, 0x0102_0304)
    };
    let s = write_mbr(&spec).unwrap().sector;
    // Boot code zero, then the signature, then two zero bytes.
    assert!(s[..440].iter().all(|&b| b == 0));
    assert_eq!(&s[440..444], [4, 3, 2, 1]);
    assert_eq!(&s[444..446], [0, 0]);
    // The entry: active, CHS 0xFE 0xFF 0xFF, 0x0C, CHS again, start, length.
    assert_eq!(s[446], 0x80);
    assert_eq!(&s[447..450], [0xFE, 0xFF, 0xFF]);
    assert_eq!(s[450], 0x0C);
    assert_eq!(&s[451..454], [0xFE, 0xFF, 0xFF]);
    assert_eq!(u32::from_le_bytes(s[454..458].try_into().unwrap()), 2048);
    assert_eq!(
        u32::from_le_bytes(s[458..462].try_into().unwrap()),
        100_000 - 2048
    );
    // The other three entries are empty, and 0x55AA ends it.
    assert!(s[462..510].iter().all(|&b| b == 0));
    assert_eq!(&s[510..512], [0x55, 0xAA]);
    // Active reads back active.
    assert!(table(&s, 512, 100_000).partitions[0].active);
}

#[test]
fn alignment_length_and_type_are_the_callers() {
    // 4 KiB aligned, 8 MiB long, NTFS/exFAT's type.
    let spec = Spec {
        alignment: 4096,
        sectors: Some(16_384),
        ptype: 0x07,
        ..Spec::new(512, 1_000_000, 7)
    };
    let m = write_mbr(&spec).unwrap();
    let t = table(&m.sector, 512, 1_000_000);
    let p = t.partitions[0];
    assert_eq!(
        (p.start, p.sectors, p.ptype, p.kind),
        (8, 16_384, 0x07, Kind::ExFatOrNtfs)
    );
    // The legacy 63 sectors, which is not a power of two, is a whole number
    // of sectors and so is allowed.
    let old = Spec {
        alignment: 63 * 512,
        ..Spec::new(512, 100_000, 1)
    };
    assert_eq!(write_mbr(&old).unwrap().partition.start, 63);
    // The whole of the rest of the disk, exactly.
    let exact = Spec {
        sectors: Some(100_000 - 2048),
        ..Spec::new(512, 100_000, 1)
    };
    assert!(write_mbr(&exact).is_ok());
    for t in [0x01u8, 0x04, 0x06, 0x0B, 0x0E, 0x83, 0xEF] {
        let m = write_mbr(&Spec {
            ptype: t,
            ..Spec::new(512, 100_000, 1)
        })
        .unwrap();
        assert_eq!(table(&m.sector, 512, 100_000).partitions[0].ptype, t);
    }
}

#[test]
fn a_disk_too_small_for_one_mib_and_a_partition() {
    // 1 MiB is 2048 sectors: one more is room for a one-sector partition.
    for cap in [1u64, 2, 2047, 2048] {
        assert_eq!(err(Spec::new(512, cap, 1)), WriteError::TooSmall, "{cap}");
    }
    let m = write_mbr(&Spec::new(512, 2049, 1)).unwrap();
    assert_eq!((m.partition.start, m.partition.sectors), (2048, 1));
    assert_eq!(table(&m.sector, 512, 2049).partitions[0].sectors, 1);
    // 4096-byte sectors: 1 MiB is 256 of them.
    assert_eq!(err(Spec::new(4096, 256, 1)), WriteError::TooSmall);
    assert_eq!(
        write_mbr(&Spec::new(4096, 257, 1)).unwrap().partition.start,
        256
    );
    // No sectors at all comes first.
    assert_eq!(err(Spec::new(512, 0, 1)), WriteError::NoCapacity);
    // An alignment that leaves no room.
    assert_eq!(
        err(Spec {
            alignment: 512 * 1000,
            ..Spec::new(512, 1000, 1)
        }),
        WriteError::TooSmall
    );
    assert_eq!(
        err(Spec {
            alignment: u64::MAX - 511,
            ..Spec::new(512, 1000, 1)
        }),
        WriteError::TooSmall
    );
}

#[test]
fn a_disk_past_two_tib_is_a_gpts_job() {
    let two_tib_512 = MAX_DISK_BYTES / 512;
    assert_eq!(two_tib_512, 1 << 32);
    // Exactly 2 TiB is allowed: the partition's length fits 32 bits.
    let m = write_mbr(&Spec::new(512, two_tib_512, 1)).unwrap();
    assert_eq!(m.partition.sectors, (1u64 << 32) - 2048);
    assert_eq!(
        table(&m.sector, 512, two_tib_512).partitions[0].sectors,
        (1u64 << 32) - 2048
    );
    assert_eq!(err(Spec::new(512, two_tib_512 + 1, 1)), WriteError::TooBig);
    assert_eq!(err(Spec::new(512, u64::MAX, 1)), WriteError::TooBig);
    // The same size in 4 KiB sectors.
    let two_tib_4k = MAX_DISK_BYTES / 4096;
    assert!(write_mbr(&Spec::new(4096, two_tib_4k, 1)).is_ok());
    assert_eq!(err(Spec::new(4096, two_tib_4k + 1, 1)), WriteError::TooBig);
    assert_eq!(err(Spec::new(4096, u64::MAX, 1)), WriteError::TooBig);
    assert_eq!(
        err(Spec::new(4096, u64::MAX / 4096 + 1, 1)),
        WriteError::TooBig,
        "the byte count would overflow"
    );
}

#[test]
fn four_kib_sectors() {
    let cap = 200_000u64;
    let m = write_mbr(&Spec::new(4096, cap, 0xCAFE_F00D)).unwrap();
    assert_eq!(m.sector.len(), 4096);
    assert_eq!(&m.sector[510..512], [0x55, 0xAA]);
    assert!(m.sector[512..].iter().all(|&b| b == 0));
    let t = table(&m.sector, 4096, cap);
    assert_eq!(t.partitions[0].start, 256);
    assert_eq!(t.partitions[0].sectors, cap - 256);
    assert_eq!(t.disk_signature, 0xCAFE_F00D);
    // 4 KiB alignment is one sector; 512 is not a whole sector.
    assert_eq!(
        write_mbr(&Spec {
            alignment: 4096,
            ..Spec::new(4096, cap, 1)
        })
        .unwrap()
        .partition
        .start,
        1
    );
    assert_eq!(
        err(Spec {
            alignment: 512,
            ..Spec::new(4096, cap, 1)
        }),
        WriteError::BadAlignment
    );
    assert_eq!(
        err(Spec {
            alignment: 4096 + 512,
            ..Spec::new(4096, cap, 1)
        }),
        WriteError::BadAlignment
    );
    // A 512-byte table is not read as a 4096 one and the reverse is refused
    // by the reader's sector length check.
    let mut r = kaimbr::Reader::new(4096, cap).unwrap();
    assert_eq!(r.feed(&m.sector[..512]).unwrap_err(), Error::SectorLen);
}

#[test]
fn a_partition_that_would_end_past_the_disk() {
    let base = Spec::new(512, 100_000, 1);
    let room = 100_000 - 2048;
    assert!(
        write_mbr(&Spec {
            sectors: Some(room),
            ..base
        })
        .is_ok()
    );
    for n in [
        room + 1,
        room + 1_000_000,
        u64::MAX,
        u64::from(u32::MAX) + 1,
    ] {
        assert_eq!(
            err(Spec {
                sectors: Some(n),
                ..base
            }),
            WriteError::PastEnd,
            "{n}"
        );
    }
    assert_eq!(
        err(Spec {
            sectors: Some(0),
            ..base
        }),
        WriteError::ZeroLength
    );
}

#[test]
fn a_zero_signature_is_allowed_and_flagged() {
    let m = write_mbr(&Spec::new(512, 100_000, 0)).unwrap();
    assert!(m.signature_is_zero);
    assert_eq!(&m.sector[440..444], [0, 0, 0, 0]);
    assert_eq!(table(&m.sector, 512, 100_000).disk_signature, 0);
    assert!(
        !write_mbr(&Spec::new(512, 100_000, 1))
            .unwrap()
            .signature_is_zero
    );
    assert!(
        !write_mbr(&Spec::new(512, 100_000, u32::MAX))
            .unwrap()
            .signature_is_zero
    );
    assert_eq!(
        table(
            &write_mbr(&Spec::new(512, 100_000, u32::MAX))
                .unwrap()
                .sector,
            512,
            100_000
        )
        .disk_signature,
        u32::MAX
    );
}

#[test]
fn other_bad_specs() {
    for ss in [0usize, 1, 256, 511, 513, 1024, 2048, 8192, usize::MAX] {
        assert_eq!(
            err(Spec::new(ss, 100_000, 1)),
            WriteError::SectorSize,
            "{ss}"
        );
    }
    for t in [0x00u8, 0x05, 0x0F, 0x85, 0xEE] {
        assert_eq!(
            err(Spec {
                ptype: t,
                ..Spec::new(512, 100_000, 1)
            }),
            WriteError::BadType,
            "{t:#x}"
        );
    }
    for a in [0u64, 1, 511, 513, 1000, u64::MAX] {
        assert_eq!(
            err(Spec {
                alignment: a,
                ..Spec::new(512, 100_000, 1)
            }),
            WriteError::BadAlignment,
            "{a}"
        );
    }
    assert_eq!(DEFAULT_ALIGNMENT, 1 << 20);
}

#[test]
fn every_spec_that_is_accepted_reads_back_as_itself() {
    // Small disks and odd alignments, both sector sizes, with and without a
    // length, in memory (sector 0 only): whatever is written is read back, and
    // nothing the reader finds is a problem.
    for ss in [512usize, 4096] {
        for cap in [2u64, 3, 255, 256, 257, 2048, 2049, 2050, 5000, 100_000] {
            for align_sectors in [1u64, 2, 8, 63, 256, 2048, 4096] {
                for len in [None, Some(1u64), Some(7), Some(cap)] {
                    let spec = Spec {
                        alignment: align_sectors * ss as u64,
                        sectors: len,
                        active: cap % 2 == 0,
                        signature: cap as u32 * 31 + align_sectors as u32,
                        ..Spec::new(ss, cap, 0)
                    };
                    match write_mbr(&spec) {
                        Ok(m) => {
                            let t = table(&m.sector, ss, cap);
                            assert!(t.problems.is_empty(), "{spec:?}: {:?}", t.problems);
                            assert_eq!(t.partitions, [m.partition], "{spec:?}");
                            assert_eq!(t.disk_signature, spec.signature);
                            let p = m.partition;
                            assert_eq!(p.start, align_sectors);
                            assert!(p.sectors >= 1 && p.end() <= cap);
                            assert_eq!(p.active, spec.active);
                        }
                        Err(e) => assert!(
                            matches!(e, WriteError::TooSmall | WriteError::PastEnd),
                            "{spec:?}: {e:?}"
                        ),
                    }
                }
            }
        }
    }
}
