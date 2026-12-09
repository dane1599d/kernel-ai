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
    assert_eq!(
        fake.violations(),
        Vec::<&str>::new(),
        "CH, TC, ISP, IOC, TD Size"
    );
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
    // A class request OUT with data: nothing would send the caller's bytes.
    let out = [0x21, 0xFF, 0, 0, 0, 0, 4, 0];
    assert_eq!(link.class(out, &mut [0; 4]), Err(crate::Error::Unsupported));
}

#[test]
fn a_stick_behind_a_hub_is_not_bound_yet() {
    let hub = Device::hub(std::vec![Some(Device::stick(speed::HIGH, 64)), None]);
    let fake = super::fake::Fake::new(std::vec![Some(hub)]);
    let mut controller = super::Controller::start(fake.clone()).unwrap();
    let mut reports = Vec::new();
    controller.enumerate(|report| reports.push(report));
    let behind = reports
        .iter()
        .find(|r| r.route != 0)
        .expect("the stick behind the hub");
    assert_eq!(behind.outcome.map(|a| a.storage), Ok(None));
    assert_eq!(controller.sticks().count(), 0);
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
    // The data ends in the TD's first TRB, so its last one is the stale TRB.
    fake.stick(1, |stick| {
        stick.script(Phase::Data, Fault::Short { bytes: 512 })
    });
    assert_eq!(
        read(&mut t, &mut link, &opened, 0, 512),
        Err(Fail::Scsi(kaiscsi::Error::ShortTransfer))
    );
    // The data's TD (the CSW's came after it) has several TRBs.
    let tds = fake.tds();
    assert!(tds[tds.len() - 2].len() > 1, "a TD of several TRBs");
    // Then one-TRB TDs on the IN ring (each command's CSW), more than the
    // ring holds: one of them is queued at the stale TRB's address, with IOC.
    let mut status = [0u8; 0];
    for round in 0..300 {
        let ready = kaiscsi::cdb::test_unit_ready();
        let done = bulk_glue::exec(
            &mut t,
            &mut link,
            &ready,
            kaiscsi::bot::Direction::None,
            &mut status,
        );
        assert!(done.is_ok(), "round {round}: {done:?}");
    }
    assert_eq!(
        read(&mut t, &mut link, &opened, 3, 2048),
        Ok(disk(&fake, 3, 2048))
    );
    assert_eq!(fake.violations(), Vec::<&str>::new());
}

#[test]
fn a_1_mib_write_reads_back() {
    let (fake, mut controller, id) = start(Device::stick(speed::SUPER, 4096));
    let mut t = transport();
    let mut link = controller.stick(id);
    let opened = bulk_glue::open(&mut t, &mut link).unwrap();
    let data: Vec<u8> = (0..1 << 20)
        .map(|i: usize| (i * 13 + i / 4096) as u8)
        .collect();
    write(&mut t, &mut link, &opened, 64, &data).expect("1 MiB written");
    assert!(disk(&fake, 64, 2048) == data);
    assert!(read(&mut t, &mut link, &opened, 64, 2048) == Ok(data));
    assert_eq!(fake.violations(), Vec::<&str>::new());
}

#[test]
fn a_smaller_valid_described_packet_is_used_and_0_is_not_bound() {
    for (speed, described, used) in [
        (speed::HIGH, 64, 64),
        (speed::FULL, 32, 32),
        (speed::HIGH, 1024, 512),
    ] {
        let mut device = Device::stick(speed, 64);
        device.stick_packet = Some(described);
        let (fake, mut controller, id) = start(device);
        let dwords = fake.endpoint(1, context::dci(BULK_IN)).unwrap();
        assert_eq!(dwords[1] >> 16, used, "described {described}");
        let mut t = transport();
        let mut link = controller.stick(id);
        let opened = bulk_glue::open(&mut t, &mut link).unwrap();
        assert_eq!(
            read(&mut t, &mut link, &opened, 0, 8),
            Ok(disk(&fake, 0, 8))
        );
    }
    let mut device = Device::stick(speed::HIGH, 64);
    device.stick_packet = Some(0);
    let fake = super::fake::Fake::new(std::vec![Some(device)]);
    let mut controller = super::Controller::start(fake.clone()).unwrap();
    let mut reports = Vec::new();
    controller.enumerate(|report| reports.push(report));
    assert_eq!(reports[0].outcome.unwrap().storage, None);
}

#[test]
fn a_get_max_lun_stall_means_one_lun() {
    let (fake, mut controller, id) = start(Device::stick(speed::HIGH, 64));
    fake.stick(1, |stick| stick.max_lun_stalls = true);
    let mut link = controller.stick(id);
    let mut answer = [0u8; 1];
    let moved = link
        .class(kaiscsi::bot::get_max_lun(0), &mut answer)
        .unwrap();
    assert_eq!((moved.bytes, moved.stalled), (0, true));
    assert_eq!(bulk_glue::max_lun(&mut link), Ok(0));
    let mut t = transport();
    assert!(
        bulk_glue::open(&mut t, &mut link).is_ok(),
        "EP0 goes on after the stall"
    );
}

#[test]
fn a_double_short_on_a_one_trb_td_is_one_event() {
    let (fake, mut controller, id) = start(Device::stick(speed::HIGH, 64));
    let mut t = transport();
    let mut link = controller.stick(id);
    let opened = bulk_glue::open(&mut t, &mut link).unwrap();
    fake.stick(1, |stick| stick.script(Phase::Data, Fault::DoubleShort));
    assert_eq!(
        read(&mut t, &mut link, &opened, 0, 8),
        Err(Fail::Scsi(kaiscsi::Error::ShortTransfer))
    );
    assert_eq!(fake.tds().last().map(Vec::len), Some(1));
    assert_eq!(
        read(&mut t, &mut link, &opened, 0, 8),
        Ok(disk(&fake, 0, 8))
    );
    assert_eq!(controller.errors(), 0);
}

#[test]
fn a_stick_whose_configuration_fails_is_not_bound() {
    let mut device = Device::stick(speed::HIGH, 64);
    device.refuses_configuration = true;
    let fake = super::fake::Fake::new(std::vec![Some(device)]);
    let mut controller = super::Controller::start(fake.clone()).unwrap();
    let mut reports = Vec::new();
    controller.enumerate(|report| reports.push(report));
    assert_eq!(
        reports[0].outcome,
        Err(crate::Error::Completion(trb::STALL))
    );
    assert_eq!(controller.sticks().count(), 0);
}
