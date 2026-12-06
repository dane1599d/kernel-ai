//! Opening a device: INQUIRY, TEST UNIT READY, READ CAPACITY(10), falling back to
//! (16) for a disk over 2 TiB, and MODE SENSE(6) for write protect (page 0x3F,
//! then page 0, then unknown). The caller
//! runs each [`Request`] (with REQUEST SENSE on a failed status) and feeds back
//! an [`Outcome`].

use crate::Error;
use crate::cdb::{self, Cdb, Inquiry};
use crate::disk::{Disk, Protection};
use crate::sense::{Sense, key};

/// A command to run, all of which return at most `alloc` bytes to the host
/// (0 for none).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub cdb: Cdb,
    pub alloc: u32,
}

/// What running a [`Request`] came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome<'a> {
    /// A good status, with the data bytes that arrived.
    Good(&'a [u8]),
    /// CHECK CONDITION, with the sense data read for it.
    Check(Sense),
    /// The command could not be completed at all (a stalled or failed transfer
    /// that recovery then cleared). Only MODE SENSE may end this way; it leaves
    /// the protection unknown. For any other command it ends the open.
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// How many times, over the whole open, a not-ready or unit-attention answer
    /// is tried again.
    pub retries: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { retries: 5 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Inquiry,
    Ready,
    Cap10,
    Cap16,
    Mode,
    Mode0,
    Done,
}

/// The open sequence. It issues at most `retries + 6` commands.
#[derive(Clone, Debug)]
pub struct Open {
    state: State,
    lim: Limits,
    tries: u32,
    commands: u32,
    inquiry: Option<Inquiry>,
    geometry: (u32, u64),
}

impl Open {
    pub fn new(lim: Limits) -> Open {
        Open {
            state: State::Inquiry,
            lim,
            tries: 0,
            commands: 0,
            inquiry: None,
            geometry: (0, 0),
        }
    }

    /// The command to run next; `None` once the open has finished or failed.
    pub fn request(&self) -> Option<Request> {
        let (cdb, alloc): (Cdb, u32) = match self.state {
            State::Inquiry => (cdb::inquiry(cdb::INQUIRY_LEN as u16), 36),
            State::Ready => (cdb::test_unit_ready(), 0),
            State::Cap10 => (cdb::read_capacity_10(), 8),
            State::Cap16 => (cdb::read_capacity_16(32), 32),
            State::Mode => (cdb::mode_sense_6(0x3F, 4), 4),
            State::Mode0 => (cdb::mode_sense_6(0x00, 4), 4),
            State::Done => return None,
        };
        Some(Request { cdb, alloc })
    }

    /// How many outcomes have been fed.
    pub fn commands(&self) -> u32 {
        self.commands
    }

    /// Feed the outcome of [`Open::request`]. `Ok(Some(disk))` ends the open;
    /// `Ok(None)` asks for [`Open::request`] again; an error ends it.
    pub fn feed(&mut self, o: Outcome<'_>) -> Result<Option<Disk>, Error> {
        if self.state == State::Done {
            return Err(Error::Sequence);
        }
        self.commands += 1;
        let r = self.step(o);
        if !matches!(r, Ok(None)) {
            self.state = State::Done;
        }
        r
    }

    fn retry(&mut self, s: Sense) -> Result<Option<Disk>, Error> {
        if !s.is_retryable() {
            return Err(Error::Check(s));
        }
        self.tries = self.tries.saturating_add(1);
        if self.tries > self.lim.retries {
            return Err(Error::NotReady);
        }
        Ok(None)
    }

    fn geometry(&mut self, block_size: u32, blocks: u64) -> Result<(), Error> {
        let inq = self.inquiry.ok_or(Error::Sequence)?;
        Disk::new(inq, block_size, blocks, Protection::Unknown)?;
        self.geometry = (block_size, blocks);
        self.state = State::Mode;
        Ok(())
    }

    fn step(&mut self, o: Outcome<'_>) -> Result<Option<Disk>, Error> {
        let mode = matches!(self.state, State::Mode | State::Mode0);
        let data = match o {
            Outcome::Good(d) => d,
            // MODE SENSE is only a hint: the stick enforces its own switch.
            // Page 0x3F first, then page 0, then no answer.
            Outcome::Failed if mode => return self.mode_next(),
            Outcome::Check(s) if mode && s.key == key::ILLEGAL_REQUEST => {
                return self.mode_next();
            }
            Outcome::Failed => return Err(Error::TransferFailed),
            Outcome::Check(s) => return self.retry(s),
        };
        match self.state {
            State::Inquiry => {
                let i = Inquiry::parse(data)?;
                if !i.is_disk() {
                    return Err(Error::NotDisk(i.qualifier << 5 | i.device_type));
                }
                self.inquiry = Some(i);
                self.state = State::Ready;
            }
            State::Ready => self.state = State::Cap10,
            State::Cap10 => match cdb::parse_capacity_10(data)? {
                // All ones: the disk is too big for this one, ask the 16-byte way.
                (u32::MAX, _) => self.state = State::Cap16,
                (last, bs) => self.geometry(bs, u64::from(last) + 1)?,
            },
            State::Cap16 => {
                let (last, bs) = cdb::parse_capacity_16(data)?;
                let blocks = last.checked_add(1).ok_or(Error::CapacityOverflow)?;
                self.geometry(bs, blocks)?;
            }
            State::Mode | State::Mode0 => {
                return match cdb::parse_write_protect(data) {
                    Ok(true) => self.finish(Protection::Protected),
                    Ok(false) => self.finish(Protection::Writable),
                    Err(_) => self.mode_next(),
                };
            }
            State::Done => return Err(Error::Sequence),
        }
        Ok(None)
    }

    fn mode_next(&mut self) -> Result<Option<Disk>, Error> {
        if self.state == State::Mode {
            self.state = State::Mode0;
            return Ok(None);
        }
        self.finish(Protection::Unknown)
    }

    fn finish(&mut self, p: Protection) -> Result<Option<Disk>, Error> {
        let inq = self.inquiry.ok_or(Error::Sequence)?;
        Disk::new(inq, self.geometry.0, self.geometry.1, p).map(Some)
    }
}
