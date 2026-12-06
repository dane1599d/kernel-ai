//! USB mass storage, protocol layer only: Bulk-Only Transport and the SCSI
//! commands a stick needs. Sans-IO: this crate builds and checks bytes, and the
//! caller moves them over the bulk endpoints. The device is the adversary: every
//! length it sends is checked against what was asked for, and anything that does
//! not add up is a named [`Error`], never a panic or an out-of-range read.
//!
//! - [`bot`]: the CBW and CSW, the class requests, and [`bot::Transport`], which
//!   tags commands, checks each CSW against the command it answers, and walks
//!   reset recovery (BOT 5.3.4). A device that keeps failing is refused.
//! - [`cdb`]: command descriptor blocks and the fixed-size replies.
//! - [`sense`]: fixed and descriptor sense data.
//! - [`disk`]: [`disk::Disk`] (a checked geometry) and [`disk::Plan`], which
//!   splits a block range into commands under a size ceiling.
//! - [`open`]: [`open::Open`], the INQUIRY, TEST UNIT READY, READ CAPACITY and
//!   MODE SENSE sequence that turns a new device into a `Disk`.
//!
//! Work is linear: each command is O(1) to build and check, a sense buffer is
//! walked once (at most 255 + 8 bytes), a [`disk::Plan`] yields one chunk per
//! ceiling's worth of blocks, and [`open::Open`] ends after a bounded number of
//! commands. Nothing allocates; `no_std`, no dependencies, no I/O.

#![no_std]
#![forbid(unsafe_code)]

pub mod bot;
pub mod cdb;
pub mod disk;
pub mod open;
pub mod sense;

/// Why something was refused. [`Error::needs_reset`] says which ones leave the
/// transport out of step (the next move is reset recovery).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    // The device broke the transport: reset recovery follows.
    /// A CSW that is not 13 bytes.
    BadCswLength(usize),
    /// A CSW that does not start with "USBS".
    BadCswSignature,
    /// A CSW for some other command than the one in flight.
    TagMismatch,
    /// A CSW status other than passed, failed or phase error.
    BadCswStatus(u8),
    /// The device said phase error.
    PhaseError,
    /// A residue bigger than the data the command asked for.
    ResidueTooBig,
    /// More data moved than the command asked for, or the caller's byte count
    /// and the residue together exceed it.
    Overrun,
    /// A CSW with no command in flight.
    Unexpected,
    /// The caller reported that a bulk transfer failed.
    TransferFailed,

    // The caller broke the rules.
    /// A command is already in flight.
    Busy,
    /// The transport awaits reset recovery.
    NeedsReset,
    /// The device failed too often and is refused.
    Refused,
    /// A recovery step out of order.
    BadRecoveryStep,
    /// A CDB of 0 or more than 16 bytes.
    BadCdbLength(usize),
    /// A CBW that is not 31 bytes of "USBC" (the device's side only).
    BadCbw,
    /// A LUN above 15.
    BadLun(u8),
    /// A data length with no direction, or a direction with no data.
    BadDirection,
    /// A data length above the limit.
    TooBig(u32),

    // The device's answers.
    /// A reply shorter than its fixed part.
    ShortData(usize),
    /// A sense response code that is not 0x70 to 0x73.
    BadSenseCode(u8),
    /// Sense data whose length runs past its buffer.
    SenseLength,
    /// A GET MAX LUN answer that is not one byte of 0 to 15.
    BadMaxLun,
    /// A block size that is not a power of two from 512 to 65536.
    BadBlockSize(u32),
    /// A disk of no blocks.
    EmptyDisk,
    /// A capacity that does not fit in 64 bits of bytes.
    CapacityOverflow,
    /// Not a direct-access device, or no device connected (the byte is the
    /// qualifier and device type).
    NotDisk(u8),
    /// The unit did not become ready within the retries.
    NotReady,
    /// The device answered CHECK CONDITION.
    Check(sense::Sense),
    /// A command out of order for [`open::Open`].
    Sequence,

    // Using a disk.
    /// A write to a write-protected disk.
    WriteProtected,
    /// A range past the end of the disk.
    OutOfRange,
    /// A ceiling smaller than one block.
    CeilingTooSmall,
    /// Fewer bytes moved than asked, with a good status.
    ShortTransfer,
}

impl Error {
    /// True when the transport is out of step and needs reset recovery.
    pub fn needs_reset(&self) -> bool {
        matches!(
            self,
            Error::BadCswLength(_)
                | Error::BadCswSignature
                | Error::TagMismatch
                | Error::BadCswStatus(_)
                | Error::PhaseError
                | Error::ResidueTooBig
                | Error::Overrun
                | Error::Unexpected
                | Error::TransferFailed
        )
    }
}
