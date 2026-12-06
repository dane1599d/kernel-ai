//! Vectors byte for byte from the specs, and a fake stick through a full open,
//! read and write.

mod common;
use common::*;
use kaiscsi::bot::{self, Cbw, Csw, CswStatus, Direction, Recovery};
use kaiscsi::cdb::{self, Cdb, Inquiry};
use kaiscsi::sense::{Sense, key};
use kaiscsi::{
    Error,
    disk::{Disk, Protection},
};

#[test]
fn a_cbw_for_inquiry_is_the_31_bytes_the_spec_shows() {
    let cbw = Cbw {
        tag: 0x1234_5678,
        data_len: 36,
        dir: Direction::In,
        lun: 0,
        cdb: cdb::inquiry(36),
    };
    let mut want = vec![0x55, 0x53, 0x42, 0x43, 0x78, 0x56, 0x34, 0x12, 36, 0, 0, 0];
    want.extend_from_slice(&[0x80, 0, 6, 0x12, 0, 0, 0, 36, 0]);
    want.resize(31, 0);
    assert_eq!(cbw.encode().unwrap().to_vec(), want);
    assert_eq!(Cbw::decode(&want).unwrap(), cbw);
    // A write: direction bit clear, LUN in the low bits.
    let w = Cbw {
        dir: Direction::Out,
        lun: 3,
        cdb: cdb::write(0, 1),
        ..cbw
    };
    let b = w.encode().unwrap();
    assert_eq!((b[12], b[13], b[14]), (0, 3, 10));
    assert_eq!(Cbw::decode(&b).unwrap(), w);
}

#[test]
fn a_cbw_with_nothing_to_move_or_a_bad_lun_is_not_built() {
    let base = Cbw {
        tag: 1,
        data_len: 0,
        dir: Direction::None,
        lun: 0,
        cdb: cdb::test_unit_ready(),
    };
    assert!(base.encode().is_ok());
    let cases = [
        (
            Cbw {
                data_len: 4,
                ..base
            },
            Error::BadDirection,
        ),
        (
            Cbw {
                dir: Direction::In,
                ..base
            },
            Error::BadDirection,
        ),
        (Cbw { lun: 16, ..base }, Error::BadLun(16)),
    ];
    for (c, e) in cases {
        assert_eq!(c.encode(), Err(e));
    }
    assert_eq!(Cdb::from_slice(&[]), Err(Error::BadCdbLength(0)));
    assert_eq!(Cdb::from_slice(&[0; 17]), Err(Error::BadCdbLength(17)));
}

#[test]
fn a_csw_is_13_bytes() {
    let b = [0x55, 0x53, 0x42, 0x53, 1, 0, 0, 0, 0x00, 0x02, 0, 0, 1];
    let c = Csw::decode(&b).unwrap();
    assert_eq!((c.tag, c.residue, c.status), (1, 0x200, 1));
    assert_eq!(c.encode(), b);
}

#[test]
fn the_class_requests_are_the_8_bytes_the_spec_shows() {
    assert_eq!(bot::mass_storage_reset(1), [0x21, 0xFF, 0, 0, 1, 0, 0, 0]);
    assert_eq!(bot::get_max_lun(2), [0xA1, 0xFE, 0, 0, 2, 0, 1, 0]);
    assert_eq!(bot::clear_halt(0x81), [0x02, 0x01, 0, 0, 0x81, 0, 0, 0]);
    assert_eq!(bot::parse_max_lun(&[3]), Ok(3));
    for bad in [&[][..], &[16], &[0, 0]] {
        assert_eq!(bot::parse_max_lun(bad), Err(Error::BadMaxLun));
    }
}

#[test]
fn cdbs_are_the_bytes_the_specs_show() {
    let z = |n| vec![0u8; n];
    assert_eq!(cdb::test_unit_ready().as_bytes(), &z(6)[..]);
    assert_eq!(cdb::inquiry(0x0124).as_bytes(), [0x12, 0, 0, 0x01, 0x24, 0]);
    assert_eq!(cdb::request_sense(96).as_bytes(), [0x03, 0, 0, 0, 96, 0]);
    assert_eq!(
        cdb::read_capacity_10().as_bytes(),
        [0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    );
    assert_eq!(
        cdb::read_capacity_16(32).as_bytes(),
        [0x9E, 0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 32, 0, 0]
    );
    assert_eq!(
        cdb::mode_sense_6(0x3F, 4).as_bytes(),
        [0x1A, 0x08, 0x3F, 0, 4, 0]
    );
    assert_eq!(
        cdb::synchronize_cache().as_bytes(),
        [0x35, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    );
    assert_eq!(
        cdb::read(0x0102_0304, 8).as_bytes(),
        [0x28, 0, 1, 2, 3, 4, 0, 0, 8, 0]
    );
    assert_eq!(
        cdb::write(0x0102_0304, 0xFFFF).as_bytes(),
        [0x2A, 0, 1, 2, 3, 4, 0, 0xFF, 0xFF, 0]
    );
    // Past a 32-bit LBA or a 16-bit count: the 16-byte forms.
    assert_eq!(
        cdb::read(0x1_0000_0002, 8).as_bytes(),
        [0x88, 0, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 8, 0, 0]
    );
    // A range that reaches LBA 2^32 is 16 bytes even when both numbers fit 10.
    assert_eq!(cdb::read(0xFFFF_FFF0, 0x100).opcode(), 0x88);
    assert_eq!(cdb::write(0xFFFF_FFFF, 2).opcode(), 0x8A);
    assert_eq!(cdb::read(0xFFFF_FF00, 0x100).opcode(), 0x28);
    assert_eq!(cdb::read(u64::MAX, 0xFFFF).opcode(), 0x88);
    assert_eq!(
        cdb::write(5, 0x1_0000).as_bytes(),
        [0x8A, 0, 0, 0, 0, 0, 0, 0, 0, 5, 0, 1, 0, 0, 0, 0]
    );
}

#[test]
fn replies_are_read_from_the_bytes_the_specs_show() {
    let i = Inquiry::parse(&inquiry_bytes(0, 0)).unwrap();
    assert!(i.is_disk() && i.removable);
    assert_eq!(cdb::text(&i.vendor), "KAI");
    assert_eq!(cdb::text(&i.product), "FAKE STICK");
    assert_eq!(
        cdb::parse_capacity_10(&[0, 0, 0x0F, 0xFF, 0, 0, 2, 0]),
        Ok((0xFFF, 512))
    );
    let c16 = [0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0x10, 0, 0xAA];
    assert_eq!(cdb::parse_capacity_16(&c16), Ok((1 << 32, 4096)));
    assert_eq!(cdb::parse_write_protect(&[3, 0, 0x80, 0]), Ok(true));
    assert_eq!(cdb::parse_write_protect(&[3, 0, 0x00, 0]), Ok(false));
}

#[test]
fn sense_is_read_in_both_formats() {
    // Fixed: UNIT ATTENTION, power on or reset (0x29), with an information LBA.
    let mut b = fixed_sense(6, 0x29, 0);
    b[0] = 0xF0;
    b[3..7].copy_from_slice(&0x1234u32.to_be_bytes());
    let s = Sense::parse(&b).unwrap();
    assert_eq!((s.key, s.asc, s.ascq), (key::UNIT_ATTENTION, 0x29, 0));
    assert_eq!(s.information, Some(0x1234));
    assert!(!s.descriptor && !s.deferred && s.is_retryable());
    // Descriptor: NOT READY, becoming ready (04/01), with an information
    // descriptor and one this crate does not read.
    let mut d = vec![0x73, 2, 0x04, 0x01, 0, 0, 0, 0];
    d.extend_from_slice(&[0x00, 0x0A, 0x80, 0, 0, 0, 0, 0, 0, 0, 0x30, 0x39]);
    d.extend_from_slice(&[0x02, 0x02, 0xAA, 0xBB]);
    d[7] = (d.len() - 8) as u8;
    let s = Sense::parse(&d).unwrap();
    assert_eq!((s.key, s.asc, s.ascq), (2, 4, 1));
    assert_eq!(s.information, Some(12345));
    assert!(s.descriptor && s.deferred);
    // Medium not present is not worth a retry.
    assert!(
        !Sense::parse(&fixed_sense(2, 0x3A, 0))
            .unwrap()
            .is_retryable()
    );
}

#[test]
fn a_full_open_read_and_write() {
    let (mut t, mut f) = (transport(), Fake::new(64));
    f.not_ready = 2;
    let d = open(&mut t, &mut f).unwrap();
    assert_eq!((d.block_size(), d.blocks(), d.bytes()), (512, 64, 32768));
    assert!(d.protection() == Protection::Writable && d.inquiry().removable);
    // INQUIRY, three tries at TEST UNIT READY (each failure then REQUEST SENSE),
    // READ CAPACITY(10), MODE SENSE.
    assert_eq!(f.opcodes, [0x12, 0, 3, 0, 3, 0, 0x25, 0x1A]);

    // Read 20 blocks from 5 under a 4096-byte ceiling: 8 + 8 + 4.
    let expect = f.data[5 * 512..25 * 512].to_vec();
    let mut got = vec![];
    for c in d.plan(5, 20, 4096, false).unwrap() {
        got.extend(chunk(&mut t, &mut f, &c, &[]).unwrap());
    }
    assert_eq!(got, expect);

    // Write 17 blocks at 40 with a 2 KiB ceiling, then flush.
    let new: Vec<u8> = (0..17 * 512).map(|i| (i % 251) as u8).collect();
    for c in d.plan(40, 17, 2048, true).unwrap() {
        let at = c.offset as usize;
        let out = &new[at..at + c.bytes as usize];
        assert_eq!(chunk(&mut t, &mut f, &c, out), Ok(vec![]));
    }
    let sync = cdb::synchronize_cache();
    assert!(
        run(&mut t, &mut f, &sync, Direction::None, 0, &[])
            .unwrap()
            .is_ok()
    );
    assert_eq!((&f.data[40 * 512..57 * 512], f.syncs), (&new[..], 1));
    assert!(t.is_idle());
}

#[test]
fn a_big_disk_is_asked_the_16_byte_way_and_no_mode_sense_means_unknown() {
    let (mut t, mut f) = (transport(), Fake::new(8));
    f.report_blocks = Some(1 << 33); // 4 TiB
    f.no_mode_sense = true;
    let d = open(&mut t, &mut f).unwrap();
    assert_eq!((d.blocks(), d.bytes()), (1 << 33, 1 << 42));
    assert_eq!(d.protection(), Protection::Unknown);
    // MODE SENSE twice, page 0x3F then page 0, each failing with REQUEST SENSE.
    assert_eq!(f.opcodes, [0x12, 0, 0x25, 0x9E, 0x1A, 3, 0x1A, 3]);
    // Up there the commands are 16 bytes.
    let c = d
        .plan((1 << 33) - 8, 8, 1 << 20, false)
        .unwrap()
        .next()
        .unwrap();
    assert_eq!(c.cdb().opcode(), 0x88);
}

#[test]
fn a_write_protected_stick_is_never_written() {
    let (mut t, mut f) = (transport(), Fake::new(8));
    f.wp = true;
    let d = open(&mut t, &mut f).unwrap();
    assert_eq!(d.protection(), Protection::Protected);
    assert_eq!(d.plan(0, 1, 4096, true).err(), Some(Error::WriteProtected));
    assert!(d.plan(0, 1, 4096, false).is_ok());
}

#[test]
fn plans_split_by_the_ceiling() {
    let d = Disk::new(inq(), 512, 100, Protection::Writable).unwrap();
    let p = d.plan(10, 25, 4096, false).unwrap();
    assert_eq!(p.chunks_left(), 4);
    let v: Vec<_> = p.map(|c| (c.lba, c.blocks, c.offset, c.bytes)).collect();
    assert_eq!(
        v,
        [
            (10, 8, 0, 4096),
            (18, 8, 4096, 4096),
            (26, 8, 8192, 4096),
            (34, 1, 12288, 512)
        ]
    );
    // A ceiling that is not a multiple of the block: rounded down.
    let c = d.plan(0, 9, 1000, false).unwrap().next().unwrap();
    assert_eq!(c.blocks, 1);
    assert_eq!(d.plan(0, 0, 4096, false).unwrap().count(), 0);
    assert_eq!(d.plan(0, 1, 511, false).err(), Some(Error::CeilingTooSmall));
    assert_eq!(d.plan(99, 2, 4096, false).err(), Some(Error::OutOfRange));
    assert_eq!(d.plan(101, 0, 4096, false).err(), Some(Error::OutOfRange));
    assert!(d.plan(100, 0, 4096, false).is_ok());
}

#[test]
fn reset_recovery_goes_step_by_step() {
    let mut t = transport();
    let cbw = t
        .begin(0, &cdb::test_unit_ready(), Direction::None, 0)
        .unwrap();
    let tag = u32::from_le_bytes([cbw[4], cbw[5], cbw[6], cbw[7]]);
    let phase = Csw {
        tag,
        residue: 0,
        status: 2,
    }
    .encode();
    assert_eq!(t.complete(0, &phase), Err(Error::PhaseError));
    assert_eq!(t.recovery(), Some(Recovery::MassStorageReset));
    let tur = cdb::test_unit_ready();
    assert_eq!(t.begin(0, &tur, Direction::None, 0), Err(Error::NeedsReset));
    // Out of order is refused and changes nothing.
    assert_eq!(
        t.recovered(Recovery::ClearHaltIn),
        Err(Error::BadRecoveryStep)
    );
    for s in [
        Recovery::MassStorageReset,
        Recovery::ClearHaltIn,
        Recovery::ClearHaltOut,
    ] {
        assert_eq!(t.recovery(), Some(s));
        t.recovered(s).unwrap();
    }
    assert!(t.is_idle() && t.recovery().is_none());
    assert!(t.begin(0, &tur, Direction::None, 0).is_ok());
    assert_eq!(t.complete(0, &[0; 13]).err(), Some(Error::BadCswSignature));
}

#[test]
fn a_good_command_after_recovery_clears_the_count() {
    let (mut t, mut f) = (transport(), Fake::new(4));
    let tur = cdb::test_unit_ready();
    let (limit, mut rounds) = (3, 0);
    // Alternating one failure with one good command never refuses the device.
    while rounds < 3 * limit {
        t.begin(0, &tur, Direction::None, 0).unwrap();
        t.transfer_failed();
        for s in [
            Recovery::MassStorageReset,
            Recovery::ClearHaltIn,
            Recovery::ClearHaltOut,
        ] {
            t.recovered(s).unwrap();
        }
        assert!(exec(&mut t, &mut f, &tur, Direction::None, 0, &[]).is_ok());
        rounds += 1;
    }
    assert!(!t.is_refused());
}

fn csw_for(cbw: &[u8; 31], residue: u32, status: u8) -> [u8; 13] {
    let tag = Cbw::decode(cbw).unwrap().tag;
    Csw {
        tag,
        residue,
        status,
    }
    .encode()
}

#[test]
fn a_padded_read_and_a_drained_failed_write_are_legal_answers() {
    // Data-In: INQUIRY for 36 sends all 36 but says only 23 are real.
    let mut t = transport();
    let cbw = t.begin(0, &cdb::inquiry(36), Direction::In, 36).unwrap();
    let c = t.complete(36, &csw_for(&cbw, 13, 0)).unwrap();
    assert_eq!(
        (c.status, c.residue, c.relevant),
        (CswStatus::Passed, 13, 23)
    );
    assert_eq!(
        Inquiry::parse(&inquiry_bytes(0, 0)[..c.relevant as usize]),
        Err(Error::ShortData(23))
    );
    // A short answer that says so: 20 of 36 moved, residue 16.
    let cbw = t.begin(0, &cdb::inquiry(36), Direction::In, 36).unwrap();
    assert_eq!(t.complete(20, &csw_for(&cbw, 16, 0)).unwrap().relevant, 20);
    // A device claiming a residue of 0 but sending less: only what came counts.
    let cbw = t.begin(0, &cdb::inquiry(36), Direction::In, 36).unwrap();
    assert_eq!(t.complete(10, &csw_for(&cbw, 0, 0)).unwrap().relevant, 10);
    // Data-Out: a write-protected stick drains all 4096 bytes, then fails the
    // command with the whole length as residue: a clean CHECK CONDITION.
    let cbw = t.begin(0, &cdb::write(0, 8), Direction::Out, 4096).unwrap();
    let c = t.complete(4096, &csw_for(&cbw, 4096, 1)).unwrap();
    assert_eq!((c.status, c.relevant), (CswStatus::Failed, 0));
    assert!(t.is_idle() && t.recovery().is_none());
    // A write that took 2048 of 4096 and said so.
    let cbw = t.begin(0, &cdb::write(0, 8), Direction::Out, 4096).unwrap();
    assert_eq!(
        t.complete(4096, &csw_for(&cbw, 2048, 0)).unwrap().relevant,
        2048
    );
}

#[test]
fn a_short_good_transfer_is_a_short_transfer() {
    let (mut t, mut f) = (transport(), Fake::new(16));
    let d = open(&mut t, &mut f).unwrap();
    let c = d.plan(0, 8, 4096, false).unwrap().next().unwrap();
    // The device answers 512 of 4096 bytes with a good status and no residue.
    let cbw = t.begin(0, &c.cdb(), Direction::In, c.bytes).unwrap();
    let done = t.complete(512, &csw_for(&cbw, 0, 0)).unwrap();
    assert_eq!(done.require(c.bytes), Err(Error::ShortTransfer));
    // The same with the residue telling the truth.
    let cbw = t.begin(0, &c.cdb(), Direction::In, c.bytes).unwrap();
    let done = t.complete(512, &csw_for(&cbw, 3584, 0)).unwrap();
    assert_eq!(done.require(c.bytes), Err(Error::ShortTransfer));
    // Whole, and a failed status (which has its own sense), are not.
    let cbw = t.begin(0, &c.cdb(), Direction::In, c.bytes).unwrap();
    assert_eq!(
        t.complete(4096, &csw_for(&cbw, 0, 0))
            .unwrap()
            .require(c.bytes),
        Ok(())
    );
    let cbw = t.begin(0, &c.cdb(), Direction::In, c.bytes).unwrap();
    assert_eq!(
        t.complete(0, &csw_for(&cbw, 4096, 1))
            .unwrap()
            .require(c.bytes),
        Ok(())
    );
}

#[test]
fn write_protect_is_asked_for_page_0_when_page_3f_is_refused() {
    let (mut t, mut f) = (transport(), Fake::new(8));
    f.mode_page0_only = true;
    f.wp = true;
    let d = open(&mut t, &mut f).unwrap();
    assert_eq!(d.protection(), Protection::Protected);
    assert_eq!(f.opcodes, [0x12, 0, 0x25, 0x1A, 3, 0x1A]);
}
