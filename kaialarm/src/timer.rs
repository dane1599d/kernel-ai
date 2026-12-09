//! A countdown timer that can pause, as pure state over a millisecond clock.

use crate::Error;

/// The longest timer: 100 days.
pub const MAX_TIMER_MS: u64 = 100 * 86_400 * 1000;

/// A timer: a length, and what is left of it. Every method takes the clock's
/// `now` in ms. The timer keeps the latest `now` it was shown (`tick`, `pause`
/// and `resume` record it; `remaining` and `done` only read it), and counts
/// from the later of that and the `now` it is asked about, so a clock that
/// steps back neither gives time back nor loses what had passed, as long as
/// the caller has ticked or paused since: a step back no tick saw may run
/// the timer long by the time stepped back. It never panics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timer {
    length: u64,
    /// What was left when it last paused or started.
    left: u64,
    /// The clock when it last started, while it runs.
    since: Option<i64>,
    /// The latest `now` shown while it ran.
    seen: i64,
}

impl Timer {
    /// A timer of `length_ms`, started at `now`: 1 ms to [`MAX_TIMER_MS`].
    pub fn start(length_ms: u64, now: i64) -> Result<Timer, Error> {
        if length_ms == 0 {
            return Err(Error::ZeroTimer);
        }
        if length_ms > MAX_TIMER_MS {
            return Err(Error::TimerTooLong);
        }
        Ok(Timer {
            length: length_ms,
            left: length_ms,
            since: Some(now),
            seen: now,
        })
    }

    pub const fn length(&self) -> u64 {
        self.length
    }

    pub const fn running(&self) -> bool {
        self.since.is_some()
    }

    /// What is left at `now`, 0 once it is done.
    pub fn remaining(&self, now: i64) -> u64 {
        match self.since {
            None => self.left,
            Some(since) => self.left.saturating_sub(passed(since, now.max(self.seen))),
        }
    }

    pub fn done(&self, now: i64) -> bool {
        self.remaining(now) == 0
    }

    /// The moment it is done, while it runs (none paused, or past `i64`).
    pub fn ends_at(&self) -> Option<i64> {
        let since = self.since?;
        since.checked_add(i64::try_from(self.left).ok()?)
    }

    /// Records `now` as the latest moment seen: a caller ticks with each
    /// reading of the clock, so a later step back loses nothing.
    pub fn tick(&mut self, now: i64) {
        if self.since.is_some() {
            self.seen = self.seen.max(now);
        }
    }

    /// Holds what is left at `now`. A timer already paused stays so.
    pub fn pause(&mut self, now: i64) {
        self.tick(now);
        self.left = self.remaining(now);
        self.since = None;
    }

    /// Runs on from `now` with what is left; a timer already running, or
    /// already done, is left as it is.
    pub fn resume(&mut self, now: i64) {
        if self.since.is_none() && self.left > 0 {
            self.since = Some(now);
            self.seen = now;
        }
    }

    /// Back to its whole length, paused.
    pub fn reset(&mut self) {
        self.left = self.length;
        self.since = None;
    }
}

/// The ms from `since` to `now`: none when `now` is before it.
pub(crate) fn passed(since: i64, now: i64) -> u64 {
    // The difference of two i64 fits a u64.
    now.abs_diff(since) * u64::from(now > since)
}
