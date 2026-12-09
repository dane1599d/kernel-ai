//! An orderly shutdown before power-off and reboot (plan 6.4 H-2, 13.3): the
//! controller is told the power is going, so it saves what it holds, rather
//! than finding the power gone (NVMe Base 2.0, 3.6.3).
//!
//! The order:
//!
//! 1. A controller not enabled, already shut down, or reporting a fatal
//!    status is left alone: nothing is written to it.
//! 2. FLUSH, when it has a volatile write cache. A FLUSH that fails is noted
//!    in the report, and the shutdown goes ahead: the controller still saves
//!    what it can. CC and CSTS are read again after it, and step 1's checks
//!    made again: a FLUSH that timed out has the host disable the controller,
//!    and a write of the CC read before it would enable it again.
//! 3. CC.SHN to a normal shutdown, keeping CC's other bits.
//! 4. CSTS.SHST polled until shutdown processing is complete, for twice
//!    RTD3E (the controller's own typical figure), at least [`MIN_WAIT_US`]
//!    and at most [`MAX_WAIT_US`], or [`DEFAULT_WAIT_US`] when it gives none.
//!    Complete wins over CSTS.CFS read at the same time: the data is saved.
//! 5. If that does not complete in time, or CSTS.CFS comes up, CC.SHN to an
//!    abrupt shutdown, polled for at most [`ABRUPT_WAIT_US`].
//!
//! Every wait is bounded by the host's clock, and the [`Report`] says what
//! happened as one line. After it, the caller touches the controller no more.

use crate::regs;
use core::fmt;

/// The wait for a normal shutdown when RTD3E is 0 (the controller says
/// nothing).
pub const DEFAULT_WAIT_US: u64 = 10_000_000;
/// The least wait however small RTD3E is: it is a typical figure, not a
/// promise.
pub const MIN_WAIT_US: u64 = 5_000_000;
/// The most wait however large RTD3E is (it can say 71 minutes).
pub const MAX_WAIT_US: u64 = 60_000_000;
/// The wait for an abrupt shutdown.
pub const ABRUPT_WAIT_US: u64 = 2_000_000;
/// The least a wait is cut to by the caller's deadline: a controller is
/// still given that long to answer.
pub const FLOOR_WAIT_US: u64 = 500_000;

/// BAR0 and a clock, as the host reaches them.
pub trait Registers {
    fn read32(&mut self, offset: usize) -> u32;
    fn write32(&mut self, offset: usize, value: u32);
    /// A monotonic clock in microseconds.
    fn now_us(&mut self) -> u64;
    /// A short pause between polls.
    fn pause(&mut self);
}

/// How long a normal shutdown is waited for, given RTD3E: twice it, from
/// [`MIN_WAIT_US`] to [`MAX_WAIT_US`].
pub fn normal_wait_us(rtd3e_us: u32) -> u64 {
    match rtd3e_us {
        0 => DEFAULT_WAIT_US,
        us => (2 * u64::from(us)).clamp(MIN_WAIT_US, MAX_WAIT_US),
    }
}

/// What came of the FLUSH before the shutdown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flush<E> {
    /// No volatile write cache, or the shutdown was not attempted.
    NotNeeded,
    Done,
    Failed(E),
}

/// What came of the shutdown itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// CC.EN was clear: there is nothing to shut down.
    NotEnabled,
    /// SHST already said complete: left as it is.
    AlreadyShutDown,
    /// CSTS.CFS was set before CC.SHN was written (before the FLUSH, or
    /// after it): left alone.
    FatalBefore,
    /// A normal shutdown completed after this long.
    Normal { waited_us: u64 },
    /// The normal shutdown did not complete within `waited_us` (or the
    /// controller went fatal during it, `fatal`), and an abrupt one was
    /// asked for; `completed` says whether that one finished.
    Abrupt {
        waited_us: u64,
        fatal: bool,
        completed: bool,
    },
}

/// The result, for one log line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Report<E> {
    pub flush: Flush<E>,
    pub outcome: Outcome,
}

impl<E> Report<E> {
    /// Whether the controller ended in a completed shutdown (or had none to
    /// do).
    pub fn clean(&self) -> bool {
        matches!(
            self.outcome,
            Outcome::NotEnabled | Outcome::AlreadyShutDown | Outcome::Normal { .. }
        ) && !matches!(self.flush, Flush::Failed(_))
    }
}

impl<E: fmt::Display> fmt::Display for Report<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let shut = matches!(
            self.outcome,
            Outcome::Normal { .. } | Outcome::Abrupt { .. }
        );
        match &self.flush {
            Flush::NotNeeded => {}
            Flush::Done => write!(f, "flushed; ")?,
            Flush::Failed(error) if shut => {
                write!(f, "FLUSH failed ({error}), shutting down anyway; ")?
            }
            Flush::Failed(error) => write!(f, "FLUSH failed ({error}); ")?,
        }
        match self.outcome {
            Outcome::NotEnabled => write!(f, "not enabled, so not shut down"),
            Outcome::AlreadyShutDown => write!(f, "already shut down; left alone"),
            Outcome::FatalBefore => write!(f, "reports a fatal status; left alone"),
            Outcome::Normal { waited_us } => {
                write!(f, "shut down normally in {} ms", waited_us / 1000)
            }
            Outcome::Abrupt {
                waited_us,
                fatal,
                completed,
            } => {
                match fatal {
                    true => write!(f, "fatal status during the shutdown")?,
                    false => write!(f, "no shutdown after {} ms", waited_us / 1000)?,
                }
                match completed {
                    true => write!(f, "; abrupt shutdown done"),
                    false => write!(f, "; abrupt shutdown did not complete either"),
                }
            }
        }
    }
}

/// How a poll of SHST ended.
enum Polled {
    Complete(u64),
    Fatal(u64),
    TimedOut(u64),
}

fn poll(regs: &mut impl Registers, wait_us: u64) -> Polled {
    let start = regs.now_us();
    loop {
        let csts = regs.read32(regs::CSTS);
        let waited = regs.now_us().saturating_sub(start);
        if csts & regs::CSTS_SHST_MASK == regs::CSTS_SHST_COMPLETE {
            return Polled::Complete(waited);
        }
        if csts & regs::CSTS_FATAL != 0 {
            return Polled::Fatal(waited);
        }
        if waited >= wait_us {
            return Polled::TimedOut(waited);
        }
        regs.pause();
    }
}

/// Why the controller is left alone, from CC and CSTS as they read now.
fn left_alone(regs: &mut impl Registers) -> Option<Outcome> {
    if regs.read32(regs::CC) & regs::CC_ENABLE == 0 {
        return Some(Outcome::NotEnabled);
    }
    let csts = regs.read32(regs::CSTS);
    if csts & regs::CSTS_SHST_MASK == regs::CSTS_SHST_COMPLETE {
        return Some(Outcome::AlreadyShutDown);
    }
    if csts & regs::CSTS_FATAL != 0 {
        return Some(Outcome::FatalBefore);
    }
    None
}

/// How long a wait of `wait_us` may take with `until_us` (on the
/// registers' clock) the caller's deadline: no longer than the time left,
/// and no shorter than [`FLOOR_WAIT_US`].
fn within(regs: &mut impl Registers, wait_us: u64, until_us: u64) -> u64 {
    let left = until_us.saturating_sub(regs.now_us());
    wait_us.min(left).max(FLOOR_WAIT_US.min(wait_us))
}

/// Shuts the controller down in the order the module describes. `flush` is
/// called (once) when there is a volatile write cache to empty; `None` when
/// there is none. Each wait ends by `until_us` on the registers' clock, or
/// after [`FLOOR_WAIT_US`] when that is past (`u64::MAX`: no deadline).
pub fn shut_down<E>(
    regs: &mut impl Registers,
    rtd3e_us: u32,
    until_us: u64,
    flush: Option<impl FnOnce() -> Result<(), E>>,
) -> Report<E> {
    if let Some(outcome) = left_alone(regs) {
        return Report {
            flush: Flush::NotNeeded,
            outcome,
        };
    }
    let flush = match flush.map(|flush| flush()) {
        None => Flush::NotNeeded,
        Some(Ok(())) => Flush::Done,
        Some(Err(error)) => Flush::Failed(error),
    };
    // The FLUSH may have changed the controller (one that timed out is
    // disabled): what is written next is from CC as it is now.
    if let Some(outcome) = left_alone(regs) {
        return Report { flush, outcome };
    }
    let cc = regs.read32(regs::CC);
    let without = cc & !regs::CC_SHN_MASK;
    regs.write32(regs::CC, without | regs::CC_SHN_NORMAL);
    let wait = within(regs, normal_wait_us(rtd3e_us), until_us);
    let (waited_us, fatal) = match poll(regs, wait) {
        Polled::Complete(waited_us) => {
            return Report {
                flush,
                outcome: Outcome::Normal { waited_us },
            };
        }
        Polled::Fatal(waited) => (waited, true),
        Polled::TimedOut(waited) => (waited, false),
    };
    regs.write32(regs::CC, without | regs::CC_SHN_ABRUPT);
    let wait = within(regs, ABRUPT_WAIT_US, until_us);
    let completed = matches!(poll(regs, wait), Polled::Complete(_));
    Report {
        flush,
        outcome: Outcome::Abrupt {
            waited_us,
            fatal,
            completed,
        },
    }
}

#[cfg(test)]
mod tests;
