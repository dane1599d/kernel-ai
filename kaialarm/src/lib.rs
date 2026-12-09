//! The clock half of Clock (P6 plan W-1): alarms, timers and a stopwatch as
//! pure functions of the time the caller passes in. Nothing here reads a
//! clock, sleeps, or delivers anything (notification delivery is D-2): a
//! caller asks "when next?" or "is it due?" with the time it has, and a
//! clock that steps back, jumps forward, or sits at an extreme of `i64` is
//! an answer, never a panic.
//!
//! Alarms are wall-clock: a local `hh:mm` on a set of weekdays in a
//! [`tzcore::Zone`], over UTC seconds. A time that does not come on a
//! spring-forward night fires at the first instant after the gap, and a time
//! that comes twice when the clocks go back fires once, the first time.
//! Timers and the stopwatch count milliseconds from whatever clock the
//! caller reads (the stopwatch laps need the sub-second).
//!
//! [`WorldClocks`] is the Clock app's list of world clocks: zones with labels,
//! each read as the local time, the offset from the person's zone and the
//! day.
//!
//! `no_std` with `alloc` (the stopwatch keeps its laps, the list its names).

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod alarm;
mod stopwatch;
mod timer;
mod world;

pub use alarm::{Alarm, AlarmClock, Days, MAX_SNOOZE_MINUTES, next_fire, snooze};
pub use stopwatch::{Lap, MAX_LAPS, Stopwatch};
pub use timer::{MAX_TIMER_MS, Timer};
pub use world::{Day, MAX_CLOCKS, MAX_LABEL, Row, WorldClocks, WorldError, offset_text};

/// Why a request was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// An hour of 24 or more, or a minute of 60 or more (24:00 and 23:60
    /// are not times of day).
    BadTime,
    /// A weekday bit past Saturday.
    BadDays,
    /// A snooze of 0 minutes or over [`MAX_SNOOZE_MINUTES`].
    BadSnooze,
    /// A snooze past the repeats the alarm allows.
    TooManySnoozes,
    /// A timer of no time at all.
    ZeroTimer,
    /// A timer past [`MAX_TIMER_MS`].
    TimerTooLong,
    /// Past [`MAX_LAPS`] laps.
    TooManyLaps,
    /// A moment too far from the epoch to take a day from.
    OutOfRange,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Error::BadTime => "not a time of day",
            Error::BadDays => "not a weekday set",
            Error::BadSnooze => "a snooze of no minutes or too many",
            Error::TooManySnoozes => "no snoozes left",
            Error::ZeroTimer => "a timer of no time",
            Error::TimerTooLong => "a timer too long",
            Error::TooManyLaps => "no more laps",
            Error::OutOfRange => "a moment out of range",
        })
    }
}
