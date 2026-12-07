//! A flow-control window (RFC 9113 5.2 and 6.9).

use crate::Code;
use crate::fail::{Failure, conn};

/// The largest window: 2^31-1.
pub const MAX_WINDOW: i64 = (1 << 31) - 1;

/// A window. It can go negative when the peer shrinks SETTINGS_INITIAL_WINDOW_SIZE
/// (6.9.2); nothing may be sent or received into it until it is positive again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window(i64);

impl Window {
    pub fn new(n: u32) -> Window {
        Window(n as i64)
    }

    /// The octets that may be sent or received now (0 when negative).
    pub fn available(self) -> u32 {
        self.0.clamp(0, MAX_WINDOW) as u32
    }

    /// The window as it is, negative or not.
    pub fn get(self) -> i64 {
        self.0
    }

    /// Take `n` octets. False, and no change, if they do not fit.
    pub fn consume(&mut self, n: u32) -> bool {
        if n as i64 > self.0.max(0) {
            return false;
        }
        self.0 -= n as i64;
        true
    }

    /// Add `n` (a WINDOW_UPDATE); false, and no change, past 2^31-1.
    pub fn grow(&mut self, n: u32) -> bool {
        self.shift(n as i64)
    }

    /// Add `delta` (a change of the initial size); false, and no change, if
    /// the result passes 2^31-1.
    pub fn shift(&mut self, delta: i64) -> bool {
        match self.0.checked_add(delta) {
            Some(v) if v <= MAX_WINDOW => {
                self.0 = v;
                true
            }
            _ => false,
        }
    }
}

pub(crate) fn overflow<T>() -> Result<T, Failure> {
    conn(Code::FlowControlError)
}
