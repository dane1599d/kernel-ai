//! The glue a host writes between `kaiscsi`'s sans-IO Bulk-Only machine and
//! a stick's [`BulkOnly`], kept in the tests: `xhci` takes `kaiscsi` as a
//! dev-dependency only. One command is its CBW out, its data, then its CSW
//! in, tried twice when the first stalls (BOT 6.7.2); a failure goes through
//! reset recovery (BOT 5.3.4) before it is named.

use super::fake::{Device, Fake};
use super::{Controller, StorageId};
use crate::Error as Usb;
use crate::storage::{BulkOnly, Pipe};
use kaiscsi::bot::{self, Completion, CswStatus, Direction, Recovery, Transport};
use kaiscsi::cdb::{self, Cdb};
use kaiscsi::disk::Disk;
use kaiscsi::open::{Limits, Open, Outcome};
use kaiscsi::sense::Sense;
use std::vec;
use std::vec::Vec;

/// The most one READ or WRITE asks for: kaiscsi's own ceiling.
pub const CEILING: u32 = 1 << 20;

/// What ended a command: the protocol's error, or the transfer's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fail {
    Scsi(kaiscsi::Error),
    Usb(Usb),
    /// A READ or WRITE whose CSW said it failed.
    Failed,
}

/// One command; `data` is what goes out, or room for what comes in.
pub fn exec(
    t: &mut Transport,
    link: &mut impl BulkOnly,
    cdb: &Cdb,
    dir: Direction,
    data: &mut [u8],
) -> Result<Completion, Fail> {
    let cbw = t
        .begin(0, cdb, dir, data.len() as u32)
        .map_err(Fail::Scsi)?;
    match link.send(&cbw) {
        Ok(moved) if !moved.stalled && moved.bytes == cbw.len() => {}
        Ok(_) => return Err(failed(t, link, None)),
        Err(error) => return Err(failed(t, link, Some(error))),
    }
    let moved = match dir {
        Direction::None => Ok(0),
        Direction::In => link.receive(data).map(|m| m.bytes),
        Direction::Out => link.send(data).map(|m| m.bytes),
    };
    let moved = match moved {
        Ok(moved) => moved,
        Err(error) => return Err(failed(t, link, Some(error))),
    };
    let mut csw = [0u8; bot::CSW_LEN];
    let mut came = None;
    for _ in 0..2 {
        match link.receive(&mut csw) {
            Ok(m) if m.stalled => continue,
            Ok(m) => {
                came = Some(m.bytes);
                break;
            }
            Err(error) => return Err(failed(t, link, Some(error))),
        }
    }
    let Some(came) = came else {
        return Err(failed(t, link, None));
    };
    t.complete(moved as u32, &csw[..came]).map_err(|error| {
        if error.needs_reset()
            && let Err(usb) = recover(t, link)
        {
            return Fail::Usb(usb);
        }
        Fail::Scsi(error)
    })
}

/// A transfer failed: reset recovery, then its name. A stick that is gone is
/// not recovered; one whose recovery fails is named by that failure.
fn failed(t: &mut Transport, link: &mut impl BulkOnly, error: Option<Usb>) -> Fail {
    let scsi = t.transfer_failed();
    if error == Some(Usb::Detached) {
        return Fail::Usb(Usb::Detached);
    }
    match recover(t, link) {
        Err(usb) => Fail::Usb(usb),
        Ok(()) => error.map_or(Fail::Scsi(scsi), Fail::Usb),
    }
}

/// Walks the transport's reset recovery: Bulk-Only Mass Storage Reset, then
/// each pipe's halt cleared. A step that fails ends it, and the transport
/// refuses the stick.
pub fn recover(t: &mut Transport, link: &mut impl BulkOnly) -> Result<(), Usb> {
    while let Some(step) = t.recovery() {
        let done = match step {
            Recovery::MassStorageReset => {
                let setup = bot::mass_storage_reset(link.interface().into());
                match link.class(setup, &mut []) {
                    Ok(moved) if moved.stalled => Err(Usb::Completion(crate::trb::STALL)),
                    Ok(_) => Ok(()),
                    Err(error) => Err(error),
                }
            }
            Recovery::ClearHaltIn => link.clear_halt(Pipe::In),
            Recovery::ClearHaltOut => link.clear_halt(Pipe::Out),
        };
        if let Err(error) = done {
            t.recovery_failed();
            return Err(error);
        }
        let _ = t.recovered(step);
    }
    Ok(())
}

/// Get Max LUN: a stall means one LUN.
pub fn max_lun(link: &mut impl BulkOnly) -> Result<u8, Fail> {
    let mut answer = [0u8; 1];
    let moved = link
        .class(bot::get_max_lun(link.interface().into()), &mut answer)
        .map_err(Fail::Usb)?;
    if moved.stalled {
        return Ok(0);
    }
    bot::parse_max_lun(&answer[..moved.bytes]).map_err(Fail::Scsi)
}

/// A command with REQUEST SENSE after a failed status: the relevant bytes
/// on a good status, the sense on a failed one.
pub fn run(
    t: &mut Transport,
    link: &mut impl BulkOnly,
    cdb: &Cdb,
    dir: Direction,
    data: &mut [u8],
) -> Result<Result<usize, Sense>, Fail> {
    let done = exec(t, link, cdb, dir, data)?;
    if done.status == CswStatus::Passed {
        return Ok(Ok(done.relevant as usize));
    }
    let mut sense = [0u8; 18];
    let got = exec(t, link, &cdb::request_sense(18), Direction::In, &mut sense)?;
    let sense = Sense::parse(&sense[..got.relevant as usize]).map_err(Fail::Scsi)?;
    Ok(Err(sense))
}

/// Get Max LUN, then kaiscsi's open: INQUIRY, TEST UNIT READY, READ
/// CAPACITY, MODE SENSE.
pub fn open(t: &mut Transport, link: &mut impl BulkOnly) -> Result<Disk, Fail> {
    max_lun(link)?;
    let mut open = Open::new(Limits::default());
    while let Some(request) = open.request() {
        let dir = match request.alloc {
            0 => Direction::None,
            _ => Direction::In,
        };
        let mut data = vec![0u8; request.alloc as usize];
        let outcome = match run(t, link, &request.cdb, dir, &mut data)? {
            Ok(len) => Outcome::Good(&data[..len]),
            Err(sense) => Outcome::Check(sense),
        };
        if let Some(disk) = open.feed(outcome).map_err(Fail::Scsi)? {
            return Ok(disk);
        }
    }
    Err(Fail::Scsi(kaiscsi::Error::Sequence))
}

/// Reads `blocks` blocks from `lba`, a READ per ceiling's worth.
pub fn read(
    t: &mut Transport,
    link: &mut impl BulkOnly,
    disk: &Disk,
    lba: u64,
    blocks: u64,
) -> Result<Vec<u8>, Fail> {
    let mut out = vec![0u8; (blocks * u64::from(disk.block_size())) as usize];
    for chunk in disk.plan(lba, blocks, CEILING, false).map_err(Fail::Scsi)? {
        let at = chunk.offset as usize;
        let room = &mut out[at..at + chunk.bytes as usize];
        let done = exec(t, link, &chunk.cdb(), Direction::In, room)?;
        if done.status != CswStatus::Passed {
            return Err(Fail::Failed);
        }
        done.require(chunk.bytes).map_err(Fail::Scsi)?;
    }
    Ok(out)
}

/// Writes `data` (whole blocks) from `lba`.
pub fn write(
    t: &mut Transport,
    link: &mut impl BulkOnly,
    disk: &Disk,
    lba: u64,
    data: &[u8],
) -> Result<(), Fail> {
    let blocks = data.len() as u64 / u64::from(disk.block_size());
    for chunk in disk.plan(lba, blocks, CEILING, true).map_err(Fail::Scsi)? {
        let at = chunk.offset as usize;
        let mut out = data[at..at + chunk.bytes as usize].to_vec();
        let done = exec(t, link, &chunk.cdb(), Direction::Out, &mut out)?;
        if done.status != CswStatus::Passed {
            return Err(Fail::Failed);
        }
        done.require(chunk.bytes).map_err(Fail::Scsi)?;
    }
    Ok(())
}

/// A controller over a fake with `device` on root port 1, enumerated, and
/// the stick bound there.
pub fn start(device: Device) -> (Fake, Controller<Fake>, StorageId) {
    let fake = Fake::new(vec![Some(device)]);
    let mut controller = Controller::start(fake.clone()).expect("the fake controller starts");
    let mut reports = Vec::new();
    controller.enumerate(|report| reports.push(report));
    let attached = reports[0].outcome.expect("the stick was set up");
    (
        fake,
        controller,
        attached.storage.expect("a stick is bound"),
    )
}
