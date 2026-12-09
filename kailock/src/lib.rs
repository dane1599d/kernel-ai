//! The lock screen's state machine (U-1, the host half). The screen locks on
//! idle, on Win+L and on resume; while it is locked, input reaches only the
//! lock field ([`Lock::route`]); an unlock needs the caller's [`Verifier`] to
//! say yes; and every wrong try makes the next wait longer, up to a cap. The
//! count of failed tries is saved ([`Effect::Persist`]) before a try is
//! checked, and read back by [`Lock::new`]: a restart never gives tries back,
//! and a saved state that cannot be read leaves the screen locked at the cap.
//!
//! Clearing the clipboard is an [`Effect`] the caller carries out, so this
//! crate takes no part in what holds it.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod persist;

use alloc::vec::Vec;

pub use persist::{LEN as SAVED_LEN, Saved, decode, encode};

/// Fewest and most digits of a PIN.
pub const PIN_MIN: usize = 4;
pub const PIN_MAX: usize = 12;
/// Most bytes of a passphrase.
pub const PASSPHRASE_MAX: usize = 256;
/// Tries that cost nothing before the waits start.
pub const FREE_TRIES: u32 = 3;
/// The first wait, which then doubles.
pub const FIRST_WAIT_MS: u64 = 5_000;
/// The longest wait.
pub const MAX_WAIT_MS: u64 = 15 * 60_000;
/// The failure count a state that cannot be read is given: the longest wait.
pub const CAPPED_FAILS: u32 = 16;
/// The shortest and longest idle time before the screen locks.
pub const IDLE_MIN_MS: u64 = 5_000;
pub const IDLE_MAX_MS: u64 = 24 * 3_600_000;

/// What the person unlocks with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// 4 to 12 ASCII digits.
    Pin,
    /// UTF-8 of at most [`PASSPHRASE_MAX`] bytes, as the caller normalised it.
    Passphrase,
}

impl Kind {
    /// Whether `secret` is one this kind accepts. A PIN is the ASCII digits
    /// only: other scripts' digits are not.
    pub fn accepts(self, secret: &str) -> bool {
        match self {
            Kind::Pin => {
                (PIN_MIN..=PIN_MAX).contains(&secret.len())
                    && secret.bytes().all(|b| b.is_ascii_digit())
            }
            Kind::Passphrase => {
                !secret.is_empty()
                    && secret.len() <= PASSPHRASE_MAX
                    && !secret.chars().any(|c| c == '\0')
            }
        }
    }
}

/// The caller's check of a secret (its key derivation is not this crate's).
pub trait Verifier {
    fn verify(&mut self, secret: &[u8]) -> bool;
}

#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub kind: Kind,
    /// Idle time before the screen locks, held between the two limits.
    pub idle_ms: u64,
}

/// Why the screen locks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Idle,
    WinL,
    Resume,
}

/// What the caller is to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Clear the clipboard.
    ClearClipboard,
    /// Keep these bytes ([`encode`]d) where [`Lock::new`] will read them.
    Persist(Vec<u8>),
    Locked,
    Unlocked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Unlocked,
    Locked,
    /// A try is being checked.
    Unlocking,
}

/// Where input goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Desktop,
    /// Only the lock field takes it.
    LockField,
}

/// Why a try was not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The screen is not locked.
    NotLocked,
    /// A try is already being checked.
    Busy,
    /// Too soon after a wrong one.
    Wait { remaining_ms: u64 },
    /// Not a secret of the kind in use. Not a try: nothing is counted.
    Malformed,
    /// The ticket is not the try in progress (the screen locked again).
    Stale,
}

/// A try being checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket(u64);

/// How a checked try came out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Unlocked,
    Wrong { wait_ms: u64 },
}

/// The wait after `fails` wrong tries: none for the first few, then doubling
/// from [`FIRST_WAIT_MS`] up to [`MAX_WAIT_MS`].
pub fn wait_after(fails: u32) -> u64 {
    if fails <= FREE_TRIES {
        return 0;
    }
    let doublings = (fails - FREE_TRIES - 1).min(20);
    (FIRST_WAIT_MS << doublings).min(MAX_WAIT_MS)
}

pub struct Lock {
    cfg: Config,
    state: State,
    fails: u32,
    /// The wait now running: when it began, and how long it is.
    wait_from: u64,
    wait_ms: u64,
    last_activity: u64,
    ticket: u64,
    fx: Vec<Effect>,
}

impl Lock {
    /// A lock at `now_ms` (the caller's monotonic clock). `saved` is what was
    /// kept: `None` the first time, else the bytes [`Effect::Persist`] gave. A
    /// state that cannot be read starts locked at the longest wait. A restart
    /// starts any wait in full: the time the machine was off is not trusted.
    pub fn new(cfg: Config, saved: Option<&[u8]>, now_ms: u64) -> Self {
        let mut cfg = cfg;
        cfg.idle_ms = cfg.idle_ms.clamp(IDLE_MIN_MS, IDLE_MAX_MS);
        let (locked, fails) = match saved {
            None => (false, 0),
            Some(bytes) => match decode(bytes) {
                Some(s) => (s.locked, s.fails),
                None => (true, CAPPED_FAILS),
            },
        };
        let mut lock = Self {
            cfg,
            state: if locked {
                State::Locked
            } else {
                State::Unlocked
            },
            fails,
            wait_from: now_ms,
            wait_ms: if locked { wait_after(fails) } else { 0 },
            last_activity: now_ms,
            ticket: 0,
            fx: Vec::new(),
        };
        if locked {
            lock.fx.push(Effect::ClearClipboard);
            lock.fx.push(Effect::Locked);
        }
        lock.persist();
        lock
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn fails(&self) -> u32 {
        self.fails
    }

    /// Where input goes now: while locked or checking, to the lock field alone.
    pub fn route(&self) -> Route {
        match self.state {
            State::Unlocked => Route::Desktop,
            State::Locked | State::Unlocking => Route::LockField,
        }
    }

    /// What the caller is to do, in order; empties the list.
    pub fn take_effects(&mut self) -> Vec<Effect> {
        core::mem::take(&mut self.fx)
    }

    fn persist(&mut self) {
        self.fx.push(Effect::Persist(encode(Saved {
            locked: self.state != State::Unlocked,
            fails: self.fails,
        })));
    }

    /// The wait still to run at `now_ms`. A clock that stepped back starts the
    /// wait again from there, so it is never longer than the schedule says.
    pub fn remaining_wait(&mut self, now_ms: u64) -> u64 {
        if now_ms < self.wait_from {
            self.wait_from = now_ms;
        }
        self.wait_ms
            .saturating_sub(now_ms.saturating_sub(self.wait_from))
    }

    /// Input was seen while unlocked.
    pub fn activity(&mut self, now_ms: u64) {
        if self.state == State::Unlocked {
            self.last_activity = now_ms;
        }
    }

    /// Time passes: locks on idle.
    pub fn tick(&mut self, now_ms: u64) {
        if self.state != State::Unlocked {
            return;
        }
        if now_ms < self.last_activity {
            // The clock stepped back: idle counts from here.
            self.last_activity = now_ms;
        }
        if now_ms - self.last_activity >= self.cfg.idle_ms {
            self.lock(Why::Idle, now_ms);
        }
    }

    /// Locks the screen. Locked already is no change; a try being checked is
    /// given up, whatever its answer will be, and the clipboard is cleared.
    pub fn lock(&mut self, _why: Why, now_ms: u64) {
        match self.state {
            State::Locked => {}
            State::Unlocked | State::Unlocking => {
                let checking = self.state == State::Unlocking;
                self.state = State::Locked;
                self.ticket += 1;
                if checking {
                    // The try in flight stays counted.
                    self.wait_from = now_ms;
                    self.wait_ms = wait_after(self.fails);
                }
                self.fx.push(Effect::ClearClipboard);
                self.fx.push(Effect::Locked);
                self.persist();
            }
        }
    }

    /// Starts a try with `secret`. The count goes up and is saved before the
    /// check, so a restart in the middle gives nothing back.
    pub fn begin(&mut self, secret: &str, now_ms: u64) -> Result<Ticket, Refused> {
        match self.state {
            State::Unlocked => return Err(Refused::NotLocked),
            State::Unlocking => return Err(Refused::Busy),
            State::Locked => {}
        }
        let remaining_ms = self.remaining_wait(now_ms);
        if remaining_ms > 0 {
            return Err(Refused::Wait { remaining_ms });
        }
        if !self.cfg.kind.accepts(secret) {
            return Err(Refused::Malformed);
        }
        self.state = State::Unlocking;
        self.fails = self.fails.saturating_add(1);
        self.persist();
        Ok(Ticket(self.ticket))
    }

    /// The caller's answer for `ticket`.
    pub fn finish(&mut self, ticket: Ticket, ok: bool, now_ms: u64) -> Result<Outcome, Refused> {
        if self.state != State::Unlocking || ticket.0 != self.ticket {
            return Err(Refused::Stale);
        }
        if ok {
            self.state = State::Unlocked;
            self.fails = 0;
            self.wait_ms = 0;
            self.last_activity = now_ms;
            self.fx.push(Effect::Unlocked);
            self.persist();
            Ok(Outcome::Unlocked)
        } else {
            self.state = State::Locked;
            self.wait_from = now_ms;
            self.wait_ms = wait_after(self.fails);
            self.persist();
            Ok(Outcome::Wrong {
                wait_ms: self.wait_ms,
            })
        }
    }

    /// [`begin`](Self::begin), the verifier, and [`finish`](Self::finish) in one.
    pub fn attempt(
        &mut self,
        secret: &str,
        now_ms: u64,
        verifier: &mut dyn Verifier,
    ) -> Result<Outcome, Refused> {
        let ticket = self.begin(secret, now_ms)?;
        let ok = verifier.verify(secret.as_bytes());
        self.finish(ticket, ok, now_ms)
    }
}
