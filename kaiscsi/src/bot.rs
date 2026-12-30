//! Bulk-Only Transport (USB Mass Storage Class, Bulk-Only Transport 1.0).

use crate::Error;
use crate::cdb::Cdb;

/// A CBW is 31 bytes.
pub const CBW_LEN: usize = 31;
/// A CSW is 13 bytes.
pub const CSW_LEN: usize = 13;
const CBW_SIG: u32 = 0x4342_5355; // "USBC"
const CSW_SIG: u32 = 0x5342_5355; // "USBS"

/// Which way the data stage goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    None,
    /// Device to host.
    In,
    /// Host to device.
    Out,
}

fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// A Command Block Wrapper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cbw {
    pub tag: u32,
    pub data_len: u32,
    pub dir: Direction,
    pub lun: u8,
    pub cdb: Cdb,
}

impl Cbw {
    pub fn encode(&self) -> Result<[u8; CBW_LEN], Error> {
        if self.lun > 15 {
            return Err(Error::BadLun(self.lun));
        }
        if (self.dir == Direction::None) != (self.data_len == 0) {
            return Err(Error::BadDirection);
        }
        let mut b = [0u8; CBW_LEN];
        b[0..4].copy_from_slice(&CBW_SIG.to_le_bytes());
        b[4..8].copy_from_slice(&self.tag.to_le_bytes());
        b[8..12].copy_from_slice(&self.data_len.to_le_bytes());
        b[12] = if self.dir == Direction::In { 0x80 } else { 0 };
        b[13] = self.lun;
        b[14] = self.cdb.len() as u8;
        b[15..15 + self.cdb.len()].copy_from_slice(self.cdb.as_bytes());
        Ok(b)
    }

    /// The device's side: read a CBW (for fake devices and tests).
    pub fn decode(b: &[u8]) -> Result<Cbw, Error> {
        if b.len() != CBW_LEN || le32(b, 0) != CBW_SIG {
            return Err(Error::BadCbw);
        }
        let len = usize::from(b[14]);
        if len > 16 {
            return Err(Error::BadCdbLength(len));
        }
        let dir = match (le32(b, 8), b[12] & 0x80) {
            (0, _) => Direction::None,
            (_, 0) => Direction::Out,
            _ => Direction::In,
        };
        Ok(Cbw {
            tag: le32(b, 4),
            data_len: le32(b, 8),
            dir,
            lun: b[13] & 0x0F,
            cdb: Cdb::from_slice(&b[15..15 + len])?,
        })
    }
}

/// A CSW's status byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CswStatus {
    Passed,
    /// CHECK CONDITION: ask REQUEST SENSE.
    Failed,
}

/// How a command ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Completion {
    pub status: CswStatus,
    pub residue: u32,
    /// The data bytes that count: for Data-In, the bytes received but no more
    /// than the command asked for less the residue; for Data-Out, the bytes the
    /// device took, the length less the residue. Use only `data[..relevant]`.
    pub relevant: u32,
}

impl Completion {
    /// A good status that moved fewer than `n` bytes is [`Error::ShortTransfer`].
    pub fn require(&self, n: u32) -> Result<(), Error> {
        if self.status == CswStatus::Passed && self.relevant < n {
            return Err(Error::ShortTransfer);
        }
        Ok(())
    }
}

/// A Command Status Wrapper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Csw {
    pub tag: u32,
    pub residue: u32,
    /// The raw status byte (0 passed, 1 failed, 2 phase error).
    pub status: u8,
}

impl Csw {
    pub fn encode(&self) -> [u8; CSW_LEN] {
        let mut b = [0u8; CSW_LEN];
        b[0..4].copy_from_slice(&CSW_SIG.to_le_bytes());
        b[4..8].copy_from_slice(&self.tag.to_le_bytes());
        b[8..12].copy_from_slice(&self.residue.to_le_bytes());
        b[12] = self.status;
        b
    }

    /// Exactly 13 bytes, "USBS", and a status of 0, 1 or 2.
    pub fn decode(b: &[u8]) -> Result<Csw, Error> {
        if b.len() != CSW_LEN {
            return Err(Error::BadCswLength(b.len()));
        }
        if le32(b, 0) != CSW_SIG {
            return Err(Error::BadCswSignature);
        }
        if b[12] > 2 {
            return Err(Error::BadCswStatus(b[12]));
        }
        Ok(Csw {
            tag: le32(b, 4),
            residue: le32(b, 8),
            status: b[12],
        })
    }
}

/// A USB control request: the 8-byte setup packet.
pub type Setup = [u8; 8];

/// Bulk-Only Mass Storage Reset (class request 0xFF) for an interface.
pub fn mass_storage_reset(interface: u16) -> Setup {
    let i = interface.to_le_bytes();
    [0x21, 0xFF, 0, 0, i[0], i[1], 0, 0]
}

/// Get Max LUN (class request 0xFE); the answer is one byte.
pub fn get_max_lun(interface: u16) -> Setup {
    let i = interface.to_le_bytes();
    [0xA1, 0xFE, 0, 0, i[0], i[1], 1, 0]
}

/// CLEAR_FEATURE(ENDPOINT_HALT) for an endpoint address.
pub fn clear_halt(endpoint: u8) -> Setup {
    [0x02, 0x01, 0, 0, endpoint, 0, 0, 0]
}

/// The highest LUN number from a Get Max LUN answer. A device that stalls the
/// request has one LUN: the caller says 0 itself.
pub fn parse_max_lun(b: &[u8]) -> Result<u8, Error> {
    match b {
        [n] if *n <= 15 => Ok(*n),
        _ => Err(Error::BadMaxLun),
    }
}

/// The steps of reset recovery, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recovery {
    MassStorageReset,
    ClearHaltIn,
    ClearHaltOut,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Idle,
    InFlight { tag: u32, dir: Direction, len: u32 },
    Recover(Recovery),
    Refused,
}

/// What the transport checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The most data one command may ask to move.
    pub max_transfer: u32,
    /// Recoveries in a row, with no good command between, before the device is
    /// refused.
    pub max_recoveries: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_transfer: 1 << 20,
            max_recoveries: 3,
        }
    }
}

/// One device's command stream: tags, checks and recovery.
#[derive(Clone, Debug)]
pub struct Transport {
    state: State,
    next_tag: u32,
    failures: u32,
    lim: Limits,
}

impl Transport {
    pub fn new(lim: Limits) -> Transport {
        Transport {
            state: State::Idle,
            next_tag: 1,
            failures: 0,
            lim,
        }
    }

    /// Start a command: the CBW to send. Data follows (if any), then the CSW.
    pub fn begin(
        &mut self,
        lun: u8,
        cdb: &Cdb,
        dir: Direction,
        data_len: u32,
    ) -> Result<[u8; CBW_LEN], Error> {
        match self.state {
            State::Idle => {}
            State::InFlight { .. } => return Err(Error::Busy),
            State::Recover(_) => return Err(Error::NeedsReset),
            State::Refused => return Err(Error::Refused),
        }
        if data_len > self.lim.max_transfer {
            return Err(Error::TooBig(data_len));
        }
        let tag = self.next_tag;
        self.next_tag = self.next_tag.wrapping_add(1).max(1);
        let cbw = Cbw {
            tag,
            data_len,
            dir,
            lun,
            cdb: *cdb,
        }
        .encode()?;
        self.state = State::InFlight {
            tag,
            dir,
            len: data_len,
        };
        Ok(cbw)
    }

    /// Finish the command with the CSW bytes and how many data bytes moved.
    /// Every error that [`needs_reset`](Error::needs_reset) has put the transport
    /// into recovery.
    ///
    /// The BOT spec lets a device pad a Data-In stage to the length asked for
    /// and report what is real in the residue, and lets a device drain a
    /// Data-Out stage and then fail it with the residue it left, so the sum of
    /// `moved` and the residue is not checked: [`Completion::relevant`] is the
    /// part of the data that counts. Known device quirks not tolerated here, each
    /// safe but costing a reset: a CSW sent in place of the data stage, and a
    /// zero-length packet before the CSW.
    pub fn complete(&mut self, moved: u32, csw: &[u8]) -> Result<Completion, Error> {
        let State::InFlight { tag, dir, len } = self.state else {
            // A CSW nobody asked for: out of step, whatever state we were in.
            return match self.state {
                State::Idle => Err(self.fail(Error::Unexpected)),
                State::Recover(_) => Err(Error::NeedsReset),
                _ => Err(Error::Refused),
            };
        };
        let c = Csw::decode(csw).map_err(|e| self.fail(e))?;
        if c.tag != tag {
            return Err(self.fail(Error::TagMismatch));
        }
        if c.status == 2 {
            return Err(self.fail(Error::PhaseError));
        }
        if c.residue > len {
            return Err(self.fail(Error::ResidueTooBig));
        }
        if moved > len {
            return Err(self.fail(Error::Overrun));
        }
        self.state = State::Idle;
        self.failures = 0;
        let real = len - c.residue;
        Ok(Completion {
            status: if c.status == 0 {
                CswStatus::Passed
            } else {
                CswStatus::Failed
            },
            residue: c.residue,
            relevant: if dir == Direction::Out {
                real
            } else {
                moved.min(real)
            },
        })
    }

    /// The caller's bulk transfer failed (a timeout, or a second stall on the
    /// CSW): go to reset recovery.
    pub fn transfer_failed(&mut self) -> Error {
        self.fail(Error::TransferFailed)
    }

    fn fail(&mut self, e: Error) -> Error {
        if self.state == State::Refused {
            return e;
        }
        self.failures = self.failures.saturating_add(1);
        self.state = if self.failures > self.lim.max_recoveries {
            State::Refused
        } else {
            State::Recover(Recovery::MassStorageReset)
        };
        e
    }

    /// The next recovery step to perform, if recovery is pending.
    pub fn recovery(&self) -> Option<Recovery> {
        match self.state {
            State::Recover(r) => Some(r),
            _ => None,
        }
    }

    /// The step was performed (the control transfer succeeded).
    pub fn recovered(&mut self, step: Recovery) -> Result<(), Error> {
        match (self.state, step) {
            (State::Recover(Recovery::MassStorageReset), Recovery::MassStorageReset) => {
                self.state = State::Recover(Recovery::ClearHaltIn)
            }
            (State::Recover(Recovery::ClearHaltIn), Recovery::ClearHaltIn) => {
                self.state = State::Recover(Recovery::ClearHaltOut)
            }
            (State::Recover(Recovery::ClearHaltOut), Recovery::ClearHaltOut) => {
                self.state = State::Idle
            }
            _ => return Err(Error::BadRecoveryStep),
        }
        Ok(())
    }

    /// A recovery control transfer failed: the device does not recover.
    pub fn recovery_failed(&mut self) {
        self.state = State::Refused;
    }

    pub fn is_idle(&self) -> bool {
        self.state == State::Idle
    }

    pub fn is_refused(&self) -> bool {
        self.state == State::Refused
    }
}
