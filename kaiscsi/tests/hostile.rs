//! The device is the adversary: each lie is a named error that leads to reset
//! recovery or to the device being refused, never a panic.

mod common;
use common::*;
use kaiscsi::Error;
use kaiscsi::bot::{Cbw, Csw, Direction, Limits, Recovery, Transport};
use kaiscsi::cdb::{self, Cdb, Inquiry};
use kaiscsi::disk::{Disk, Protection};
use kaiscsi::open::{Limits as OpenLimits, Open, Outcome};
use kaiscsi::sense::{MAX_SENSE, Sense, key};

/// A transport with one command in flight; its tag.
fn in_flight(len: u32) -> (Transport, u32) {
    let mut t = transport();
    let cdb = cdb::read(0, 1);
    let cbw = t.begin(0, &cdb, Direction::In, len).unwrap();
    (t, Cbw::decode(&cbw).unwrap().tag)
}

fn csw(tag: u32, residue: u32, status: u8) -> Vec<u8> {
    Csw {
        tag,
        residue,
        status,
    }
    .encode()
    .to_vec()
}

fn assert_recovery(t: &Transport, e: Error) {
    assert!(e.needs_reset(), "{e:?}");
    assert_eq!(t.recovery(), Some(Recovery::MassStorageReset), "{e:?}");
}

type Lie = Box<dyn Fn(u32) -> (u32, Vec<u8>)>;

#[test]
fn a_lying_csw_sends_the_transport_to_reset_recovery() {
    let sig = |t| {
        let mut b = csw(t, 0, 0);
        b[0] = b'X';
        b
    };
    let cases: Vec<(&str, Lie, Error)> = vec![
        (
            "signature",
            Box::new(move |t| (512, sig(t))),
            Error::BadCswSignature,
        ),
        (
            "tag",
            Box::new(|t| (512, csw(t + 1, 0, 0))),
            Error::TagMismatch,
        ),
        (
            "old tag",
            Box::new(|_| (512, csw(0, 0, 0))),
            Error::TagMismatch,
        ),
        (
            "short",
            Box::new(|t| (512, csw(t, 0, 0)[..12].to_vec())),
            Error::BadCswLength(12),
        ),
        (
            "long",
            Box::new(|t| (512, [csw(t, 0, 0), vec![0]].concat())),
            Error::BadCswLength(14),
        ),
        ("empty", Box::new(|_| (512, vec![])), Error::BadCswLength(0)),
        (
            "status 3",
            Box::new(|t| (512, csw(t, 0, 3))),
            Error::BadCswStatus(3),
        ),
        (
            "status 255",
            Box::new(|t| (512, csw(t, 0, 255))),
            Error::BadCswStatus(255),
        ),
        (
            "phase error",
            Box::new(|t| (512, csw(t, 0, 2))),
            Error::PhaseError,
        ),
        (
            "residue past the request",
            Box::new(|t| (512, csw(t, 513, 0))),
            Error::ResidueTooBig,
        ),
        (
            "residue u32::MAX",
            Box::new(|t| (0, csw(t, u32::MAX, 1))),
            Error::ResidueTooBig,
        ),
        (
            "more moved than asked",
            Box::new(|t| (513, csw(t, 0, 0))),
            Error::Overrun,
        ),
    ];
    for (what, make, want) in cases {
        let (mut t, tag) = in_flight(512);
        let (moved, bytes) = make(tag);
        let e = t.complete(moved, &bytes).unwrap_err();
        assert_eq!(e, want, "{what}");
        assert_recovery(&t, e);
        let tur = cdb::test_unit_ready();
        assert_eq!(
            t.begin(0, &tur, Direction::None, 0),
            Err(Error::NeedsReset),
            "{what}"
        );
    }
}

#[test]
fn a_csw_for_a_command_never_sent_is_refused() {
    let mut t = transport();
    let e = t.complete(0, &csw(1, 0, 0)).unwrap_err();
    assert_eq!(e, Error::Unexpected);
    assert_recovery(&t, e);
    // The same after a command that was already answered.
    let (mut t, tag) = in_flight(512);
    t.complete(512, &csw(tag, 0, 0)).unwrap();
    let e = t.complete(512, &csw(tag, 0, 0)).unwrap_err();
    assert_eq!(e, Error::Unexpected);
    assert_recovery(&t, e);
    // And a second CBW while one is in flight.
    let (mut t, _) = in_flight(512);
    assert_eq!(
        t.begin(0, &cdb::read(0, 1), Direction::In, 512),
        Err(Error::Busy)
    );
}

#[test]
fn a_short_answer_with_the_residue_to_match_is_not_a_lie() {
    // 36 of 512 asked for, residue saying so: a normal short answer.
    let (mut t, tag) = in_flight(512);
    assert_eq!(
        t.complete(36, &csw(tag, 476, 0)).map(|r| r.residue),
        Ok(476)
    );
    // A failed status with residue the whole request: a normal CHECK CONDITION.
    let (mut t, tag) = in_flight(512);
    assert!(t.complete(0, &csw(tag, 512, 1)).is_ok());
}

#[test]
fn a_device_that_keeps_failing_is_refused_and_a_good_command_resets_the_count() {
    let lim = Limits {
        max_transfer: 1 << 20,
        max_recoveries: 2,
    };
    let mut t = Transport::new(lim);
    let tur = cdb::test_unit_ready();
    for n in 1..=3u32 {
        t.begin(0, &tur, Direction::None, 0).unwrap();
        t.transfer_failed();
        if n <= 2 {
            assert_eq!(t.recovery(), Some(Recovery::MassStorageReset));
            for s in [
                Recovery::MassStorageReset,
                Recovery::ClearHaltIn,
                Recovery::ClearHaltOut,
            ] {
                t.recovered(s).unwrap();
            }
        }
    }
    assert!(t.is_refused() && t.recovery().is_none());
    assert_eq!(t.begin(0, &tur, Direction::None, 0), Err(Error::Refused));
    assert_eq!(
        t.recovered(Recovery::MassStorageReset),
        Err(Error::BadRecoveryStep)
    );
    // A reset that the device fails is the end of it too.
    let mut t = transport();
    t.begin(0, &tur, Direction::None, 0).unwrap();
    t.transfer_failed();
    t.recovery_failed();
    assert_eq!(t.begin(0, &tur, Direction::None, 0), Err(Error::Refused));
}

#[test]
fn an_oversized_command_is_not_sent() {
    let mut t = Transport::new(Limits {
        max_transfer: 4096,
        max_recoveries: 3,
    });
    let r = cdb::read(0, 9);
    assert_eq!(
        t.begin(0, &r, Direction::In, 4097),
        Err(Error::TooBig(4097))
    );
    assert!(t.is_idle());
    assert!(t.begin(0, &r, Direction::In, 4096).is_ok());
}

fn geometry_from_device(bs: u32, last10: u32) -> Result<Disk, Error> {
    let (mut t, mut f) = (transport(), Fake::new(8));
    f.report_block_size = Some(bs);
    f.report_blocks = Some(u64::from(last10) + 1);
    open(&mut t, &mut f)
}

#[test]
fn a_block_size_that_is_not_sane_is_refused_whatever_the_device_says() {
    for bs in [
        0,
        1,
        100,
        256,
        511,
        513,
        1000,
        3072,
        65535,
        65537,
        131_072,
        1 << 31,
        u32::MAX,
    ] {
        assert_eq!(
            geometry_from_device(bs, 7).err(),
            Some(Error::BadBlockSize(bs)),
            "{bs}"
        );
    }
    for bs in [512, 1024, 2048, 4096, 8192, 32768, 65536] {
        assert!(geometry_from_device(bs, 7).is_ok(), "{bs}");
    }
}

#[test]
fn a_capacity_that_overflows_is_refused() {
    let mk = |last: u64, bs: u32| {
        let mut f = Fake::new(8);
        f.report_blocks = Some(last.wrapping_add(1));
        f.report_block_size = Some(bs);
        let mut t = transport();
        open(&mut t, &mut f).err()
    };
    // 2^55 blocks of 512 bytes is 2^64: one byte too many.
    assert_eq!(mk((1 << 55) - 1, 512), Some(Error::CapacityOverflow));
    assert_eq!(mk((1 << 55) - 1, 4096), Some(Error::CapacityOverflow));
    assert_eq!(mk(u64::MAX - 1, 512), Some(Error::CapacityOverflow));
    // Just under is fine.
    assert!(mk((1 << 55) - 2, 512).is_none());
    assert_eq!(
        Disk::new(inq(), 512, 0, Protection::Writable),
        Err(Error::EmptyDisk)
    );
    assert_eq!(
        Disk::new(inq(), 512, 1 << 55, Protection::Writable),
        Err(Error::CapacityOverflow)
    );
    // A last LBA of u64::MAX: `last + 1` would wrap to nothing.
    assert_eq!(mk(u64::MAX, 512), Some(Error::CapacityOverflow));
}

#[test]
fn sense_that_runs_past_its_buffer_or_is_not_sense_is_refused() {
    let fixed = fixed_sense(2, 4, 1);
    assert!(Sense::parse(&fixed).is_ok());
    for n in 0..8 {
        assert_eq!(Sense::parse(&fixed[..n]), Err(Error::ShortData(n)));
    }
    // The header claims 10 more bytes; every cut before that is refused.
    for n in 8..18 {
        assert_eq!(Sense::parse(&fixed[..n]), Err(Error::SenseLength), "{n}");
    }
    let mut big = fixed.clone();
    big[7] = 255;
    assert_eq!(Sense::parse(&big), Err(Error::SenseLength));
    for code in [0x00, 0x6F, 0x74, 0x7F, 0xF4, 0xFF] {
        let mut b = fixed.clone();
        b[0] = code;
        assert_eq!(
            Sense::parse(&b),
            Err(Error::BadSenseCode(code)),
            "{code:#x}"
        );
    }
    // Descriptors: one whose length runs past the end, a lone header byte.
    let desc = |body: &[u8]| {
        let mut d = vec![0x72, 6, 0x29, 0, 0, 0, 0, body.len() as u8];
        d.extend_from_slice(body);
        d
    };
    assert!(Sense::parse(&desc(&[0x02, 0x02, 0, 0])).is_ok());
    assert_eq!(
        Sense::parse(&desc(&[0x00, 0x0A, 0x80, 0, 0, 0])),
        Err(Error::SenseLength)
    );
    assert_eq!(
        Sense::parse(&desc(&[0x02, 0x03, 0, 0])),
        Err(Error::SenseLength)
    );
    assert_eq!(Sense::parse(&desc(&[0x02])), Err(Error::SenseLength));
    // An information descriptor of the wrong size is skipped, not read.
    assert_eq!(
        Sense::parse(&desc(&[0x00, 0x02, 0x80, 0]))
            .unwrap()
            .information,
        None
    );
    // Bytes after what the header counts are not read.
    let mut long = fixed;
    long.extend_from_slice(&[0xFF; 40]);
    assert_eq!(Sense::parse(&long).unwrap().asc, 4);
}

#[test]
fn sense_work_is_bounded_by_its_length() {
    // The worst case: 2-byte descriptors all the way (type 2, length 0).
    let mut d = vec![0x72, 3, 0x11, 0, 0, 0, 0, 254];
    d.extend((0..254).map(|i| if i % 2 == 0 { 2 } else { 0 }));
    assert_eq!(d.len(), MAX_SENSE - 1);
    let mut work = 0;
    let s = Sense::parse_counted(&d, &mut work).unwrap();
    assert_eq!((s.key, s.asc), (3, 0x11));
    assert_eq!(work, 127);
    // A fixed one is the same for any length.
    let mut work = 0;
    Sense::parse_counted(&fixed_sense(3, 1, 1), &mut work).unwrap();
    assert_eq!(work, 0);
}

fn feed_all(o: &mut Open, outcomes: &[Outcome<'_>]) -> Result<Option<Disk>, Error> {
    let mut last = Ok(None);
    for x in outcomes {
        last = o.feed(*x);
    }
    last
}

#[test]
fn open_refuses_what_is_not_a_disk() {
    for (ty, q, want) in [
        (5u8, 0u8, 5u8),
        (0, 1, 0x20),
        (0, 3, 0x60),
        (0x1F, 0, 0x1F),
        (3, 0, 3),
    ] {
        let b = inquiry_bytes(ty, q);
        let mut o = Open::new(OpenLimits::default());
        assert_eq!(
            o.feed(Outcome::Good(&b)),
            Err(Error::NotDisk(want)),
            "{ty} {q}"
        );
        assert!(o.request().is_none());
    }
}

#[test]
fn open_gives_up_on_a_device_that_never_gets_ready() {
    let (mut t, mut f) = (transport(), Fake::new(4));
    f.always_attention = true;
    assert_eq!(open(&mut t, &mut f).err(), Some(Error::NotReady));
    // INQUIRY, then TEST UNIT READY and its REQUEST SENSE six times (5 retries).
    assert_eq!(f.opcodes.len(), 1 + 6 * 2);
    // Open's own count: bounded by the retries plus the steps.
    let s = Sense::parse(&fixed_sense(6, 0x29, 0)).unwrap();
    let mut o = Open::new(OpenLimits { retries: 4 });
    o.feed(Outcome::Good(&inquiry_bytes(0, 0))).unwrap();
    assert_eq!(o.feed(Outcome::Good(&[])), Ok(None)); // ready
    for _ in 0..4 {
        assert_eq!(o.feed(Outcome::Check(s)), Ok(None));
    }
    assert_eq!(o.feed(Outcome::Check(s)), Err(Error::NotReady));
    assert_eq!(o.commands(), 2 + 5);
}

#[test]
fn open_stops_on_sense_it_cannot_retry_and_on_short_or_extra_answers() {
    let ok = inquiry_bytes(0, 0);
    let bad = |k, a| Outcome::Check(Sense::parse(&fixed_sense(k, a, 0)).unwrap());
    let mut o = Open::new(OpenLimits::default());
    let r = feed_all(&mut o, &[Outcome::Good(&ok), bad(2, 0x3A)]);
    assert!(matches!(r, Err(Error::Check(s)) if s.asc == 0x3A));
    assert_eq!(o.feed(Outcome::Good(&[])), Err(Error::Sequence));
    // Every reply cut short, at every stage that has data.
    let cap10 = [0, 0, 0, 7, 0, 0, 2, 0];
    let stages: [&[u8]; 4] = [&ok, &[], &cap10, &[3, 0, 0, 0]];
    for stage in [0, 2] {
        for cut in 0..stages[stage].len() {
            let mut o = Open::new(OpenLimits::default());
            let mut r = Ok(None);
            for (i, d) in stages.iter().enumerate().take(stage + 1) {
                r = o.feed(Outcome::Good(if i == stage { &d[..cut] } else { d }));
            }
            assert!(
                matches!(r, Err(Error::ShortData(n)) if n == cut),
                "{stage} {cut}"
            );
        }
    }
    // A MODE SENSE reply cut short, or none at all, is not a reason to refuse the
    // stick: the protection is unknown after page 0x3F and page 0 both fail.
    for outcomes in [
        [Outcome::Good(&[3, 0, 0]), Outcome::Good(&[])],
        [Outcome::Failed, Outcome::Failed],
        [bad(5, 0x24), bad(5, 0x24)],
        [Outcome::Good(&[1, 0, 0x80, 0]), Outcome::Failed],
    ] {
        let mut o = Open::new(OpenLimits::default());
        let up = [
            Outcome::Good(&ok),
            Outcome::Good(&[]),
            Outcome::Good(&cap10),
        ];
        feed_all(&mut o, &up).unwrap();
        let d = feed_all(&mut o, &outcomes).unwrap().unwrap();
        assert_eq!(d.protection(), kaiscsi::disk::Protection::Unknown);
    }
    // A failed transfer of any other command ends the open.
    let mut o = Open::new(OpenLimits::default());
    assert_eq!(o.feed(Outcome::Failed), Err(Error::TransferFailed));
    // A check on MODE SENSE that is not "illegal request" is an error.
    let mut o = Open::new(OpenLimits::default());
    let good = [
        Outcome::Good(&ok),
        Outcome::Good(&[]),
        Outcome::Good(&cap10),
    ];
    let r = feed_all(
        &mut o,
        &[good[0], good[1], good[2], bad(key::MEDIUM_ERROR, 0x11)],
    );
    assert!(matches!(r, Err(Error::Check(s)) if s.key == key::MEDIUM_ERROR));
}

#[test]
fn a_range_of_a_hundred_million_blocks_is_planned_in_linear_chunks() {
    let d = Disk::new(inq(), 512, 1 << 40, Protection::Writable).unwrap();
    let ceiling = 1 << 20;
    let blocks = 100_000_000u64;
    let p = d.plan(3, blocks, ceiling, false).unwrap();
    // One division says how many; the iterator makes exactly that many.
    assert_eq!(p.chunks_left(), blocks.div_ceil(2048));
    let (mut chunks, mut total, mut next) = (0u64, 0u64, 3u64);
    for c in p {
        chunks += 1;
        assert!(c.bytes <= ceiling && c.blocks > 0);
        assert_eq!((c.lba, c.offset), (next, total));
        next += u64::from(c.blocks);
        total += u64::from(c.bytes);
    }
    assert_eq!(chunks, blocks.div_ceil(2048));
    assert_eq!(total, blocks * 512);
    let last = d
        .plan((1 << 40) - 1, 1, 512, false)
        .unwrap()
        .next()
        .unwrap();
    assert_eq!(last.cdb().opcode(), 0x88);
    assert_eq!(
        d.plan((1 << 40) - 1, 2, 512, false).err(),
        Some(Error::OutOfRange)
    );
    assert_eq!(
        d.plan(u64::MAX, 2, 512, false).err(),
        Some(Error::OutOfRange)
    );
}

#[test]
fn the_parsers_never_panic_on_noise() {
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let cbw = Cbw {
        tag: 7,
        data_len: 512,
        dir: Direction::In,
        lun: 0,
        cdb: cdb::read(9, 1),
    };
    let mut desc = vec![0x72, 3, 0x11, 0, 0, 0, 0, 16];
    desc.extend_from_slice(&[0x00, 0x0A, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 5, 0x02, 0x00]);
    let seeds = [
        fixed_sense(2, 4, 1),
        inquiry_bytes(0, 0),
        csw(9, 0, 0),
        desc,
        cbw.encode().unwrap().to_vec(),
        vec![0, 0, 0xFF, 0xFF, 0, 0, 2, 0, 0, 0, 0, 0],
        vec![3, 0, 0x80, 0],
    ];
    let mut got = [0u32; 5]; // sense, inquiry, csw, cbw, disk got through
    for round in 0..4000 {
        let mut b = seeds[round % seeds.len()].clone();
        for _ in 0..(next() % 4) {
            let i = next() as usize % b.len();
            b[i] = next() as u8;
        }
        if next() % 4 == 0 {
            b.truncate(next() as usize % (b.len() + 1));
        }
        let mut w = 0;
        got[0] += Sense::parse_counted(&b, &mut w).is_ok() as u32;
        assert!(w <= 128);
        got[1] += Inquiry::parse(&b).is_ok() as u32;
        got[2] += Csw::decode(&b).is_ok() as u32;
        got[3] += Cbw::decode(&b).is_ok() as u32;
        let _ = cdb::parse_capacity_10(&b);
        let _ = cdb::parse_capacity_16(&b);
        let _ = cdb::parse_write_protect(&b);
        let _ = Cdb::from_slice(&b);
        // Block sizes that are powers of two as well as noise.
        let bs = if next() % 2 == 0 {
            512 << (next() % 8)
        } else {
            next() as u32
        };
        got[4] += Disk::new(inq(), bs, next() >> (next() % 64), Protection::Unknown).is_ok() as u32;
    }
    // The noise gets past each first check often enough to mean something.
    assert!(got.iter().all(|n| *n > 100), "{got:?}");
}
