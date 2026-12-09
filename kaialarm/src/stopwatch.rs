//! A stopwatch with laps, as pure state over a millisecond clock.

use crate::{Error, timer::passed};
use alloc::vec::Vec;

/// The most laps kept: more are refused, none are dropped.
pub const MAX_LAPS: usize = 1000;

/// One lap: its number from 1, its length, and the time on the watch at its
/// end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lap {
    pub number: u32,
    pub split: u64,
    pub total: u64,
}

/// A stopwatch. It keeps the latest `now` it was shown (`tick`, `stop` and
/// `lap` record it; `elapsed` only reads it) and counts to the later of that
/// and the `now` it is asked about, so a clock that steps back loses nothing
/// the caller had ticked, stopped or lapped at; a step back that no call saw
/// is lost, and the watch holds the time it had seen. A `now` before the
/// moment it started counts as no time passed, and the time never passes
/// `u64::MAX` ms.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stopwatch {
    before: u64,
    since: Option<i64>,
    /// The latest `now` shown while it ran.
    seen: i64,
    laps: Vec<Lap>,
}

impl Stopwatch {
    pub fn new() -> Stopwatch {
        Stopwatch::default()
    }

    pub const fn running(&self) -> bool {
        self.since.is_some()
    }

    /// The time on the watch at `now`.
    pub fn elapsed(&self, now: i64) -> u64 {
        match self.since {
            None => self.before,
            Some(since) => self
                .before
                .saturating_add(passed(since, now.max(self.seen))),
        }
    }

    /// Starts it at `now`; a stopwatch already running is left as it is.
    pub fn start(&mut self, now: i64) {
        if self.since.is_none() {
            self.since = Some(now);
            self.seen = now;
        }
    }

    /// Records `now` as the latest moment seen while it runs.
    pub fn tick(&mut self, now: i64) {
        if self.since.is_some() {
            self.seen = self.seen.max(now);
        }
    }

    /// Stops it, holding the time.
    pub fn stop(&mut self, now: i64) {
        self.tick(now);
        self.before = self.elapsed(now);
        self.since = None;
    }

    /// Marks a lap at `now`. A stopped watch laps at the time it holds.
    pub fn lap(&mut self, now: i64) -> Result<Lap, Error> {
        if self.laps.len() >= MAX_LAPS {
            return Err(Error::TooManyLaps);
        }
        self.tick(now);
        let total = self.elapsed(now);
        let last = self.laps.last().map_or(0, |l| l.total);
        let lap = Lap {
            number: self.laps.len() as u32 + 1,
            split: total.saturating_sub(last),
            total,
        };
        self.laps.push(lap);
        Ok(lap)
    }

    pub fn laps(&self) -> &[Lap] {
        &self.laps
    }

    /// The numbers of the shortest and the longest lap, once there are two.
    /// A tie goes to the first lap (the lowest number), for both.
    pub fn best_and_worst(&self) -> Option<(u32, u32)> {
        if self.laps.len() < 2 {
            return None;
        }
        let best = self.laps.iter().min_by_key(|l| (l.split, l.number))?;
        let worst = self.laps.iter().max_by_key(|l| (l.split, !l.number))?;
        Some((best.number, worst.number))
    }

    /// Clears the time and the laps.
    pub fn reset(&mut self) {
        *self = Stopwatch::default();
    }
}
