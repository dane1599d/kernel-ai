//! A hostile stick, and a controller that reports what was not asked for
//! (plan 6.4 H-3): each case ends in a named error and then recovery, or a
//! detach; never a panic, and never a wait that does not end.

use super::bulk_glue::{self, Fail, read, start};
use super::fake::{BULK_IN, Device, Fake, Fault, Phase, State};
use super::{Change, Controller};
use crate::regs::speed;
use crate::storage::{BulkOnly, Pipe};
use crate::{Error, context, trb};
use kaiscsi::bot::Transport;
use kaiscsi::disk::Disk;
use std::vec::Vec;

fn transport() -> Transport {
    Transport::new(Default::default())
}

/// A high-speed stick, opened.
fn opened() -> (Fake, Controller<Fake>, super::StorageId, Transport, Disk) {
    let (fake, mut controller, id) = start(Device::stick(speed::HIGH, 1024));
    let mut t = transport();
    let disk = bulk_glue::open(&mut t, &mut controller.stick(id)).expect("the stick opens");
    (fake, controller, id, t, disk)
}

fn disk_bytes(fake: &Fake, lba: usize, blocks: usize) -> Vec<u8> {
    fake.stick(1, |stick| {
        stick.disk[lba * 512..(lba + blocks) * 512].to_vec()
    })
}

/// Polls, then services the ports, as a host does: the changes.
fn service(controller: &mut Controller<Fake>) -> Vec<Change> {
    controller.poll(|_| {});
    let mut changes = Vec::new();
    controller.service_ports(|change| changes.push(change));
    changes
}

fn count(fake: &Fake, kind: u8) -> usize {
    fake.commands().iter().filter(|&&c| c == kind).count()
}

/// After a failure, a read goes again and gives the disk's bytes.
fn reads_again(
    fake: &Fake,
    controller: &mut Controller<Fake>,
    id: super::StorageId,
    t: &mut Transport,
    disk: &Disk,
) {
    assert!(t.is_idle(), "recovered");
    let got = read(t, &mut controller.stick(id), disk, 5, 64).expect("reads again");
    assert_eq!(got, disk_bytes(fake, 5, 64));
}

#[test]
fn a_stall_on_bulk_in_mid_transfer_is_cleared_and_the_bytes_counted() {
    let (fake, mut controller, id, mut t, disk) = opened();
    fake.stick(1, |stick| {
        stick.script(Phase::Data, Fault::Stall { after: 4096 })
    });
    let resets = count(&fake, trb::RESET_ENDPOINT);
    // The 4 KiB before the stall count; the CSW after it says the rest did
    // not come.
    assert_eq!(
        read(&mut t, &mut controller.stick(id), &disk, 0, 64),
        Err(Fail::Scsi(kaiscsi::Error::ShortTransfer))
    );
    assert_eq!(count(&fake, trb::RESET_ENDPOINT), resets + 1);
    assert!(fake.stick(1, |stick| stick.clears.contains(&BULK_IN)));
    let dci = context::dci(BULK_IN);
    assert_ne!(fake.bulk_state(1, dci), Some(State::Halted));
    reads_again(&fake, &mut controller, id, &mut t, &disk);
}

#[test]
fn a_stall_on_the_csw_is_tried_once_more() {
    let (fake, mut controller, id, mut t, disk) = opened();
    fake.stick(1, |stick| {
        stick.script(Phase::Status, Fault::Stall { after: 0 })
    });
    let got =
        read(&mut t, &mut controller.stick(id), &disk, 2, 8).expect("the CSW came the second time");
    assert_eq!(got, disk_bytes(&fake, 2, 8));
}

#[test]
fn an_event_longer_than_its_trb_is_refused_and_recovered() {
    let (fake, mut controller, id, mut t, disk) = opened();
    fake.stick(1, |stick| stick.script(Phase::Data, Fault::BigResidue));
    assert_eq!(
        read(&mut t, &mut controller.stick(id), &disk, 0, 8),
        Err(Fail::Usb(Error::BadEvent))
    );
    assert!(count(&fake, trb::STOP_ENDPOINT) >= 1, "the TD was stopped");
    assert_eq!(fake.stick(1, |stick| stick.resets), 1);
    reads_again(&fake, &mut controller, id, &mut t, &disk);
}

#[test]
fn an_event_for_a_trb_never_queued_is_refused_and_recovered() {
    let (fake, mut controller, id, mut t, disk) = opened();
    fake.stick(1, |stick| stick.script(Phase::Data, Fault::Stray));
    assert_eq!(
        read(&mut t, &mut controller.stick(id), &disk, 0, 8),
        Err(Fail::Usb(Error::BadEvent))
    );
    assert!(controller.errors() >= 1);
    reads_again(&fake, &mut controller, id, &mut t, &disk);
}

#[test]
fn babble_and_transaction_errors_are_named_and_recovered() {
    for (fault, code) in [
        (Fault::Babble, 3),
        (Fault::TransactionError, trb::TRANSACTION_ERROR),
    ] {
        let (fake, mut controller, id, mut t, disk) = opened();
        fake.stick(1, |stick| stick.script(Phase::Data, fault));
        assert_eq!(
            read(&mut t, &mut controller.stick(id), &disk, 0, 8),
            Err(Fail::Usb(Error::Completion(code)))
        );
        assert!(count(&fake, trb::RESET_ENDPOINT) >= 1, "{fault:?}");
        reads_again(&fake, &mut controller, id, &mut t, &disk);
    }
}

#[test]
fn a_bad_csw_is_named_and_recovered() {
    let (fake, mut controller, id, mut t, disk) = opened();
    fake.stick(1, |stick| stick.script(Phase::Status, Fault::BadCsw));
    assert_eq!(
        read(&mut t, &mut controller.stick(id), &disk, 0, 8),
        Err(Fail::Scsi(kaiscsi::Error::BadCswSignature))
    );
    // Recovery cleared both pipes on the device.
    assert_eq!(fake.stick(1, |stick| stick.clears.len()), 2);
    reads_again(&fake, &mut controller, id, &mut t, &disk);
}

#[test]
fn a_max_lun_past_15_is_refused_and_the_stick_detached() {
    let (fake, mut controller, id) = start(Device::stick(speed::HIGH, 64));
    fake.stick(1, |stick| stick.max_lun = 16);
    let mut t = transport();
    assert_eq!(
        bulk_glue::open(&mut t, &mut controller.stick(id)),
        Err(Fail::Scsi(kaiscsi::Error::BadMaxLun))
    );
    fake.unplug(1);
    assert_eq!(
        service(&mut controller),
        [Change::Detached { port: 1, route: 0 }]
    );
    assert_eq!(controller.sticks().count(), 0);
    assert_eq!(controller.stick(id).send(&[0; 31]), Err(Error::Detached));
    assert!(!fake.enabled(1));
}

#[test]
fn a_reset_that_never_finishes_times_out_and_the_stick_is_refused() {
    let (fake, mut controller, id, mut t, disk) = opened();
    // The CBW stalls, and the Bulk-Only reset recovery sends never ends.
    fake.stick(1, |stick| {
        stick.script(Phase::Command, Fault::Stall { after: 0 });
        stick.reset_hangs = true;
    });
    let before = fake.now();
    assert_eq!(
        read(&mut t, &mut controller.stick(id), &disk, 0, 8),
        Err(Fail::Usb(Error::Timeout))
    );
    assert!(
        fake.now() - before >= 1_000_000_000,
        "waited on the HAL's clock"
    );
    assert!(t.is_refused());
    // The control endpoint was stepped past the reset, and answers again.
    assert!(count(&fake, trb::STOP_ENDPOINT) >= 1);
    fake.stick(1, |stick| stick.reset_hangs = false);
    assert_eq!(bulk_glue::max_lun(&mut controller.stick(id)), Ok(0));
}

#[test]
fn a_nak_for_good_times_out_and_the_td_is_stepped_over() {
    let (fake, mut controller, id, mut t, disk) = opened();
    controller.set_bulk_timeout(20_000_000);
    fake.stick(1, |stick| stick.script(Phase::Data, Fault::Nak));
    let stops = count(&fake, trb::STOP_ENDPOINT);
    assert_eq!(
        read(&mut t, &mut controller.stick(id), &disk, 0, 8),
        Err(Fail::Usb(Error::Timeout))
    );
    // The TD stopped, then each pipe stopped and renewed by the recovery.
    assert_eq!(count(&fake, trb::STOP_ENDPOINT), stops + 3);
    // The Stopped event the stop raised is not kept for the next poll.
    assert_eq!(controller.poll(|_| {}), 0);
    // The reset ended the NAKs.
    reads_again(&fake, &mut controller, id, &mut t, &disk);
}

#[test]
fn an_unplug_mid_transfer_ends_in_a_detach() {
    let (fake, mut controller, id, mut t, disk) = opened();
    fake.stick(1, |stick| stick.script(Phase::Data, Fault::Vanish));
    assert_eq!(
        read(&mut t, &mut controller.stick(id), &disk, 0, 8),
        Err(Fail::Usb(Error::Detached))
    );
    let mut link = controller.stick(id);
    assert_eq!(link.receive(&mut [0; 13]), Err(Error::Detached));
    assert_eq!(link.clear_halt(Pipe::In), Err(Error::Detached));
    assert_eq!(
        service(&mut controller),
        [Change::Detached { port: 1, route: 0 }]
    );
    assert_eq!(controller.sticks().count(), 0);
    assert!(!fake.enabled(1));
}

#[test]
fn a_stick_plugged_in_after_one_left_is_not_reached_by_the_old_handle() {
    let (fake, mut controller, old) = start(Device::stick(speed::HIGH, 64));
    fake.unplug(1);
    service(&mut controller);
    fake.plug(1, Device::stick(speed::SUPER, 64));
    let changes = service(&mut controller);
    let new = match changes.as_slice() {
        [Change::Attached(report)] => report.outcome.expect("set up").storage.expect("bound"),
        other => panic!("{other:?}"),
    };
    assert_ne!(old, new);
    assert_eq!(controller.stick(old).send(&[0; 31]), Err(Error::Detached));
    let mut t = transport();
    assert!(bulk_glue::open(&mut t, &mut controller.stick(new)).is_ok());
}

#[test]
fn a_set_tr_dequeue_that_fails_in_recovery_is_got_past_and_reads_go_on() {
    let (fake, mut controller, id, mut t, disk) = opened();
    fake.stick(1, |stick| {
        stick.script(Phase::Data, Fault::Stall { after: 512 })
    });
    fake.fail_next(trb::SET_DEQUEUE, 5);
    assert_eq!(
        read(&mut t, &mut controller.stick(id), &disk, 0, 8),
        Err(Fail::Scsi(kaiscsi::Error::ShortTransfer))
    );
    // Reset Endpoint went, Set TR Dequeue failed, so the pipe was stopped
    // and its context renewed.
    assert!(count(&fake, trb::CONFIGURE_ENDPOINT) >= 2);
    reads_again(&fake, &mut controller, id, &mut t, &disk);
}

#[test]
fn a_recovery_that_fails_keeps_the_stall_s_code_and_is_owed() {
    let (fake, mut controller, id, mut t, disk) = opened();
    fake.stick(1, |stick| {
        stick.script(Phase::Data, Fault::Stall { after: 0 })
    });
    fake.fail_next(trb::RESET_ENDPOINT, 5);
    // The stall's code, not the failed command's; the glue's reset recovery
    // then resets the pipe, which is still halted.
    assert_eq!(
        read(&mut t, &mut controller.stick(id), &disk, 0, 8),
        Err(Fail::Usb(Error::Completion(trb::STALL)))
    );
    assert_ne!(
        fake.bulk_state(1, context::dci(BULK_IN)),
        Some(State::Halted)
    );
    reads_again(&fake, &mut controller, id, &mut t, &disk);
}

#[test]
fn a_pipe_takes_the_next_transfer_right_after_a_timeout_or_a_bad_event() {
    let (fake, mut controller, id) = start(Device::stick(speed::HIGH, 64));
    controller.set_bulk_timeout(20_000_000);
    let mut link = controller.stick(id);
    // A READ's CBW, by hand, then its data NAKed once: the receive times out.
    let mut t = transport();
    let read8 = kaiscsi::cdb::read(0, 8);
    let cbw = t
        .begin(0, &read8, kaiscsi::bot::Direction::In, 4096)
        .unwrap();
    assert_eq!(link.send(&cbw).map(|m| m.bytes), Ok(31));
    fake.stick(1, |stick| stick.script(Phase::Data, Fault::NakOnce));
    let mut data = [0u8; 4096];
    assert_eq!(link.receive(&mut data), Err(Error::Timeout));
    // With no recovery at all, the next receive gets the data, then the CSW.
    let moved = link.receive(&mut data).unwrap();
    assert_eq!((moved.bytes, moved.stalled), (4096, false));
    assert!(data[..] == disk_bytes(&fake, 0, 8)[..]);
    let mut csw = [0u8; 13];
    assert_eq!(link.receive(&mut csw).map(|m| m.bytes), Ok(13));
    assert!(t.complete(4096, &csw).is_ok());
    // A bad event, and the same.
    let cbw = t
        .begin(0, &read8, kaiscsi::bot::Direction::In, 4096)
        .unwrap();
    assert_eq!(link.send(&cbw).map(|m| m.bytes), Ok(31));
    fake.stick(1, |stick| stick.script(Phase::Data, Fault::Stray));
    assert_eq!(link.receive(&mut data), Err(Error::BadEvent));
    let moved = link.receive(&mut csw).unwrap();
    assert_eq!(
        (moved.bytes, moved.stalled),
        (13, false),
        "the CSW comes next"
    );
}

#[test]
fn an_out_stall_mid_write_goes_on_to_the_csw() {
    let (fake, mut controller, id, mut t, disk) = opened();
    fake.stick(1, |stick| {
        stick.script(Phase::Data, Fault::Stall { after: 4096 })
    });
    let data = std::vec![0x5A; 8 * 512];
    assert_eq!(
        bulk_glue::write(&mut t, &mut controller.stick(id), &disk, 0, &data),
        Err(Fail::Failed)
    );
    assert!(t.is_idle(), "the CSW came, and it said failed");
    assert!(fake.stick(1, |stick| stick.clears.contains(&super::fake::BULK_OUT)));
    bulk_glue::write(&mut t, &mut controller.stick(id), &disk, 0, &data).expect("writes again");
    assert_eq!(disk_bytes(&fake, 0, 8), data);
}

#[test]
fn an_abandon_that_fails_is_owed_and_a_bare_receive_runs_it_first() {
    let (fake, mut controller, id) = start(Device::stick(speed::HIGH, 64));
    controller.set_bulk_timeout(20_000_000);
    let mut t = transport();
    let mut link = controller.stick(id);
    let read8 = kaiscsi::cdb::read(0, 8);
    let cbw = t
        .begin(0, &read8, kaiscsi::bot::Direction::In, 4096)
        .unwrap();
    assert_eq!(link.send(&cbw).map(|m| m.bytes), Ok(31));
    // The data NAKed once: the receive times out, and the abandon's Set TR
    // Dequeue fails, so the pipe owes its recovery.
    fake.stick(1, |stick| stick.script(Phase::Data, Fault::NakOnce));
    fake.fail_next(trb::SET_DEQUEUE, 5);
    let mut data = [0u8; 4096];
    assert_eq!(link.receive(&mut data), Err(Error::Timeout));
    let clears = fake.stick(1, |stick| stick.clears.len());
    // A bare receive, no protocol recovery: the owed recovery runs first
    // (CLEAR_FEATURE included), then the data comes.
    let moved = link.receive(&mut data).unwrap();
    assert_eq!((moved.bytes, moved.stalled), (4096, false));
    assert!(data[..] == disk_bytes(&fake, 0, 8)[..]);
    assert_eq!(fake.stick(1, |stick| stick.clears.len()), clears + 1);
}
