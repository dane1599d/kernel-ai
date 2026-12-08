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
    assert_eq!(count(&fake, trb::STOP_ENDPOINT), stops + 1);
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
