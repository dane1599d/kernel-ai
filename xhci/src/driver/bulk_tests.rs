//! A fake Bulk-Only stick read and written end to end (plan 6.4 H-3): the
//! driver binds it at enumeration, and kaiscsi's machine drives it through
//! [`BulkOnly`] over `bulk_glue`, as a host would.

use super::bulk_glue::{self, Fail, read, start, write};
use super::fake::{BULK_IN, BULK_OUT, Device, Fault, Phase};
use crate::context;
use crate::regs::speed;
use crate::storage::{BulkOnly, TRB_SPAN};
use crate::trb;
use kaiscsi::bot::Transport;
use kaiscsi::cdb::op;
use std::vec::Vec;

fn transport() -> Transport {
    Transport::new(Default::default())
}

/// What the stick's disk holds from `lba`, `blocks` long.
fn disk(fake: &super::fake::Fake, lba: usize, blocks: usize) -> Vec<u8> {
    fake.stick(1, |stick| {
        stick.disk[lba * 512..(lba + blocks) * 512].to_vec()
    })
}

#[test]
fn a_stick_is_opened_read_and_written_through_kaiscsi() {
    let (fake, mut controller, id) = start(Device::stick(speed::HIGH, 4096));
    let mut t = transport();
    let mut link = controller.stick(id);
    assert_eq!(link.interface(), 0);
    let opened = bulk_glue::open(&mut t, &mut link).expect("the stick opens");
    assert_eq!((opened.blocks(), opened.block_size()), (4096, 512));
    assert_eq!(&opened.inquiry().vendor, b"KAI     ");
    let first = read(&mut t, &mut link, &opened, 0, 8).expect("a read");
    assert_eq!(first, disk(&fake, 0, 8));
    let data: Vec<u8> = (0..16 * 512).map(|i| (i % 251) as u8).collect();
    write(&mut t, &mut link, &opened, 100, &data).expect("a write");
    assert_eq!(disk(&fake, 100, 16), data);
    assert_eq!(read(&mut t, &mut link, &opened, 100, 16), Ok(data));
    let ops = fake.stick(1, |stick| stick.ops.clone());
    for wanted in [
        op::INQUIRY,
        op::TEST_UNIT_READY,
        op::READ_CAPACITY_10,
        op::MODE_SENSE_6,
        op::READ_10,
        op::WRITE_10,
    ] {
        assert!(ops.contains(&wanted), "{wanted:#x} ran");
    }
    assert!(t.is_idle());
}

#[test]
fn a_1_mib_read_goes_over_tds_and_64k_boundaries_and_round_the_ring() {
    let (fake, mut controller, id) = start(Device::stick(speed::HIGH, 4096));
    let mut t = transport();
    let mut link = controller.stick(id);
    let opened = bulk_glue::open(&mut t, &mut link).unwrap();
    // Twelve 1 MiB reads put more TRBs on the IN ring than it holds.
    for round in 0..12u64 {
        let lba = round * 7;
        let got = read(&mut t, &mut link, &opened, lba, 2048).expect("1 MiB");
        assert!(got == disk(&fake, lba as usize, 2048), "round {round}");
    }
    let tds = fake.tds();
    let big: Vec<_> = tds
        .iter()
        .filter(|td| td.iter().map(|t| t.1 as usize).sum::<usize>() == 256 * 1024)
        .collect();
    // Four TDs a read, each cut at 64 KiB.
    assert_eq!(big.len(), 4 * 12);
    for td in &tds {
        for &(at, len) in td {
            assert!(len as u64 <= TRB_SPAN);
            assert_eq!(
                at / TRB_SPAN,
                (at + len as u64 - 1) / TRB_SPAN,
                "crosses 64 KiB"
            );
        }
    }
    assert!(fake.across_links() > 0, "a TD went on past the ring's Link");
}

#[test]
fn each_speed_gets_its_packet_size_and_superspeed_its_burst() {
    for (speed, packet, bursts) in [
        (speed::FULL, 64, (0, 0)),
        (speed::HIGH, 512, (0, 0)),
        (speed::SUPER, 1024, (3, 1)),
    ] {
        let (fake, mut controller, id) = start(Device::stick(speed, 256));
        for (address, burst, kind) in [
            (BULK_IN, bursts.0, context::BULK_IN),
            (BULK_OUT, bursts.1, context::BULK_OUT),
        ] {
            let dwords = fake
                .endpoint(1, context::dci(address))
                .expect("the endpoint was configured");
            assert_eq!(dwords[1] >> 16, packet, "speed {speed}");
            assert_eq!((dwords[1] >> 8) & 0xFF, burst, "speed {speed}");
            assert_eq!((dwords[1] >> 3) & 0x7, u32::from(kind));
            assert_eq!(dwords[4] & 0xFFFF, 3072, "the bulk average TRB length");
        }
        let mut t = transport();
        let mut link = controller.stick(id);
        let opened = bulk_glue::open(&mut t, &mut link).unwrap();
        let got = read(&mut t, &mut link, &opened, 3, 64).unwrap();
        assert_eq!(got, disk(&fake, 3, 64), "speed {speed}");
    }
}

#[test]
fn a_short_read_is_named_and_the_next_command_goes() {
    let (fake, mut controller, id) = start(Device::stick(speed::HIGH, 256));
    let mut t = transport();
    let mut link = controller.stick(id);
    let opened = bulk_glue::open(&mut t, &mut link).unwrap();
    fake.stick(1, |stick| {
        stick.script(Phase::Data, Fault::Short { bytes: 512 })
    });
    assert_eq!(
        read(&mut t, &mut link, &opened, 0, 8),
        Err(Fail::Scsi(kaiscsi::Error::ShortTransfer))
    );
    assert!(
        t.is_idle(),
        "a short read with a good CSW is no transport fault"
    );
    assert_eq!(
        read(&mut t, &mut link, &opened, 0, 8),
        Ok(disk(&fake, 0, 8))
    );
}

#[test]
fn a_short_packet_reported_twice_is_let_pass() {
    let (fake, mut controller, id) = start(Device::stick(speed::HIGH, 1024));
    let mut t = transport();
    let mut link = controller.stick(id);
    let opened = bulk_glue::open(&mut t, &mut link).unwrap();
    // The data ends in the TD's first TRB, and the controller reports the
    // TD's last TRB after it as well.
    fake.stick(1, |stick| stick.script(Phase::Data, Fault::DoubleShort));
    assert_eq!(
        read(&mut t, &mut link, &opened, 0, 512),
        Err(Fail::Scsi(kaiscsi::Error::ShortTransfer))
    );
    assert_eq!(
        read(&mut t, &mut link, &opened, 0, 512),
        Ok(disk(&fake, 0, 512))
    );
    assert_eq!(controller.errors(), 0);
}

#[test]
fn a_stick_at_low_speed_is_not_bound() {
    let fake = super::fake::Fake::new(std::vec![Some(Device::stick(speed::LOW, 16))]);
    let mut controller = super::Controller::start(fake.clone()).unwrap();
    let mut reports = Vec::new();
    controller.enumerate(|report| reports.push(report));
    let attached = reports[0].outcome.expect("set up");
    assert_eq!(attached.storage, None);
    assert_eq!(controller.sticks().count(), 0);
    assert!(
        fake.commands()
            .iter()
            .filter(|&&c| c == trb::CONFIGURE_ENDPOINT)
            .count()
            == 0
    );
}

#[test]
fn class_requests_other_than_the_interface_s_are_refused() {
    let (_fake, mut controller, id) = start(Device::stick(speed::HIGH, 16));
    let mut link = controller.stick(id);
    // A standard request, and a class request to interface 1.
    let standard = crate::descriptor::get_descriptor(1, 0, 18);
    assert_eq!(
        link.class(standard, &mut [0; 18]),
        Err(crate::Error::Unsupported)
    );
    let elsewhere = kaiscsi::bot::get_max_lun(1);
    assert_eq!(
        link.class(elsewhere, &mut [0; 1]),
        Err(crate::Error::Unsupported)
    );
    assert_eq!(bulk_glue::max_lun(&mut link), Ok(0));
}

#[test]
fn a_short_td_s_last_trb_is_not_waited_for_once_the_ring_comes_round() {
    let (fake, mut controller, id) = start(Device::stick(speed::HIGH, 4096));
    // A TRB swallowed as the short TD's late event would hang its TD: the
    // timeout is short, so that would fail fast.
    controller.set_bulk_timeout(50_000_000);
    let mut t = transport();
    let mut link = controller.stick(id);
    let opened = bulk_glue::open(&mut t, &mut link).unwrap();
    fake.stick(1, |stick| {
        stick.script(Phase::Data, Fault::Short { bytes: 512 })
    });
    assert_eq!(
        read(&mut t, &mut link, &opened, 0, 512),
        Err(Fail::Scsi(kaiscsi::Error::ShortTransfer))
    );
    for round in 0..12u64 {
        let got = read(&mut t, &mut link, &opened, round, 2048);
        assert_eq!(
            got.map(|g| g == disk(&fake, round as usize, 2048)),
            Ok(true)
        );
    }
    assert!(fake.across_links() > 0);
}
