//! The lock screen's state machine (U-1, the host half). The screen locks on
//! idle, on Win+L and on resume; while it is locked, input reaches only the
//! lock field ([`Lock::route`]); an unlock needs the caller's [`Verifier`] to
//! say yes; and every wrong try makes the next wait longer, up to a cap. The
//! count of failed tries is written to the caller's [`Store`] and the write
//! must succeed *before* the verifier is called ([`Lock::attempt`], or
//! [`Lock::begin`] and [`Pending::saved`]): a power cut during the check gives
//! no try back. [`Lock::new`] reads the bytes back: a restart always starts
//! locked, and a saved state that is missing or cannot be read starts at the
//! cap.
//!
//! **Time.** Every `now_ms` is one monotonic clock that counts the time the
//! machine is suspended; a wall clock would let a step forward end a wait.
//!
//! **What the saved bytes are.** A checksum catches corruption, not tampering:
//! anyone who can write the file can reset the count or put back an older one.
//! The bytes must be kept where only the trusted path writes them, with
//! tamper protection from the disk's encryption or trusted storage (U-3).
//!
//! **Input.** [`Lock::route`] is binding: while it says
//! [`Route::LockField`], nothing else sees a key or a pointer event, and a
//! paste into the lock field is refused ([`PASTE_INTO_FIELD`]).
//!
//! Clearing the clipboard is an [`Effect`] the caller carries out, so this
//! crate takes no part in what holds it.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod persist;

use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

pub use persist::{LEN as SAVED_LEN, Saved, decode, encode};

/// A paste into the lock field is refused: a secret is typed.
pub const PASTE_INTO_FIELD: bool = false;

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

/// Where the saved bytes live: the caller's durable, trusted store.
pub trait Store {
    /// Writes `bytes` so that a power cut after this returns keeps them.
    /// `false` if it could not.
    fn save(&mut self, bytes: &[u8]) -> bool;
}

/// How [`Lock::new`] starts.
#[derive(Clone, Copy, Debug)]
pub enum Start<'a> {
    /// No secret was ever set: nothing to lock.
    /// Only for a machine whose secret has just been set, never for
    /// re-creating a lock whose state was lost: that is [`Start::Missing`].
    FirstSetup,
    /// What the store held. Whatever it says, the screen starts locked.
    Saved(&'a [u8]),
    /// A secret was set and the store has nothing (a missing file, a read
    /// that failed): the cap, as an empty or damaged one.
    Missing,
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
    /// Keep these bytes. Every `Persist` goes to the one store, in the order
    /// the effects come; a host that writes them late or out of order can roll
    /// the count back.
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
    /// The store would not take the count: the try is refused and not counted.
    Store,
    /// Too soon after a wrong one.
    Wait { remaining_ms: u64 },
    /// Not a secret of the kind in use. Not a try: nothing is counted.
    Malformed,
    /// The ticket is not the try in progress (the screen locked again).
    Stale,
}

/// A try begun: its count is not yet saved, so nothing can check it.
#[derive(Debug)]
pub struct Pending {
    bytes: Vec<u8>,
    ticket: u64,
}

impl Pending {
    /// What the store must hold before the check.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The caller has written [`bytes`](Self::bytes) and it is durable: the
    /// ticket [`Lock::finish`] takes.
    pub fn saved(self) -> Ticket {
        Ticket(self.ticket)
    }
}

/// A try whose count is saved.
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

/// Where the next lock's tickets start: each instance takes a range of its own,
/// so a late yes made for one is stale in another.
static NEXT_RANGE: AtomicU64 = AtomicU64::new(0);

/// Tickets an instance can hand out before its range meets the next.
const RANGE: u64 = 1 << 32;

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
    /// A lock at `now_ms`. Any saved state starts locked, at the wait the count
    /// says, in full: the time the machine was off is not trusted, and nor is a
    /// saved "unlocked" (a machine suspended unlocked and cut off boots here).
    pub fn new(cfg: Config, start: Start<'_>, now_ms: u64) -> Self {
        let mut cfg = cfg;
        cfg.idle_ms = cfg.idle_ms.clamp(IDLE_MIN_MS, IDLE_MAX_MS);
        let (locked, fails) = match start {
            Start::FirstSetup => (false, 0),
            Start::Saved(bytes) => match decode(bytes) {
                Some(s) => (true, s.fails),
                None => (true, CAPPED_FAILS),
            },
            Start::Missing => (true, CAPPED_FAILS),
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
            ticket: NEXT_RANGE
                .fetch_add(1, Ordering::Relaxed)
                .wrapping_mul(RANGE),
            fx: Vec::new(),
        };
        if locked {
            lock.fx.push(Effect::ClearClipboard);
            lock.fx.push(Effect::Locked);
        }
        lock.persist();
        lock
    }

    /// The idle time before the screen locks, held between [`IDLE_MIN_MS`] and
    /// [`IDLE_MAX_MS`].
    pub fn set_idle_ms(&mut self, idle_ms: u64) {
        self.cfg.idle_ms = idle_ms.clamp(IDLE_MIN_MS, IDLE_MAX_MS);
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn fails(&self) -> u32 {
        self.fails
    }

    /// Where input goes now, and it is binding: while locked or checking, the
    /// lock field alone takes keys and pointer events, and a paste into it is
    /// refused ([`PASTE_INTO_FIELD`]).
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

    fn saved_form(&self) -> Vec<u8> {
        encode(Saved {
            locked: self.state != State::Unlocked,
            fails: self.fails,
        })
    }

    fn persist(&mut self) {
        let bytes = self.saved_form();
        self.fx.push(Effect::Persist(bytes));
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

    /// Locks the screen. Locked already is no change. A try being checked is
    /// given up, whatever its answer will be, and stays counted; that is no new
    /// lock, so nothing is announced again. From unlocked the clipboard is
    /// cleared. The wait is the count's.
    pub fn lock(&mut self, _why: Why, now_ms: u64) {
        let was = self.state;
        if was == State::Locked {
            return;
        }
        self.state = State::Locked;
        self.ticket = self.ticket.wrapping_add(1);
        self.wait_from = now_ms;
        self.wait_ms = wait_after(self.fails);
        if was == State::Unlocked {
            self.fx.push(Effect::ClearClipboard);
            self.fx.push(Effect::Locked);
        }
        self.persist();
    }

    /// Starts a try with `secret`; callers should use [`attempt`](Self::attempt),
    /// which keeps the order below. The count goes up here, and the [`Pending`]
    /// holds the bytes that must be durable before the verifier is called, and
    /// the same bytes are queued as an [`Effect::Persist`] so that an earlier
    /// one cannot overwrite them. The order is the caller's promise: write
    /// [`Pending::bytes`], then [`Pending::saved`], then verify, then
    /// [`finish`](Self::finish) (which records an answer, and is no check). A
    /// try whose bytes cannot be written is given back with
    /// [`cancel`](Self::cancel), and only before the verifier has been called.
    /// A store that keeps failing keeps the screen locked: keep its slot
    /// preallocated, so that writing it does not itself need memory.
    pub fn begin(&mut self, secret: &str, now_ms: u64) -> Result<Pending, Refused> {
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
        // Each try has a ticket of its own: a late answer to an earlier one
        // is stale.
        self.ticket = self.ticket.wrapping_add(1);
        let bytes = self.saved_form();
        self.fx.push(Effect::Persist(bytes.clone()));
        Ok(Pending {
            bytes,
            ticket: self.ticket,
        })
    }

    /// The store would not take `pending`: the try is refused and not counted,
    /// and the count before it is queued to be kept. Only before the verifier
    /// has been called.
    pub fn cancel(&mut self, pending: Pending) {
        if self.state == State::Unlocking && pending.ticket == self.ticket {
            self.state = State::Locked;
            self.fails = self.fails.saturating_sub(1);
            self.ticket = self.ticket.wrapping_add(1);
            // The count is back where it was, for the store too.
            self.persist();
        }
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

    /// [`begin`](Self::begin), the write to `store`, the verifier and
    /// [`finish`](Self::finish) in one. The store takes the count first: if it
    /// cannot, the verifier is not called and the try is refused uncounted
    /// ([`Refused::Store`]); if power is cut during the verifier, the count is
    /// already durable.
    pub fn attempt(
        &mut self,
        secret: &str,
        now_ms: u64,
        store: &mut dyn Store,
        verifier: &mut dyn Verifier,
    ) -> Result<Outcome, Refused> {
        let pending = self.begin(secret, now_ms)?;
        if !store.save(pending.bytes()) {
            self.cancel(pending);
            return Err(Refused::Store);
        }
        let ticket = pending.saved();
        let ok = verifier.verify(secret.as_bytes());
        self.finish(ticket, ok, now_ms)
    }
}
