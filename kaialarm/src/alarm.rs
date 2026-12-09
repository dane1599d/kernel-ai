//! Alarms: the next moment a local `hh:mm` on a set of weekdays comes, and a
//! watch that fires it once however the clock moves.

use crate::Error;
use tzcore::civil::{civil_from_days, days_from_civil, weekday};
use tzcore::{DateTime, Resolved, Zone};

/// The longest snooze, a day.
pub const MAX_SNOOZE_MINUTES: u32 = 1440;
/// The furthest moment (UTC seconds, either side of the epoch) a question is
/// answered for: about 34,000 years, well inside what a zone is exact for.
const REACH: i64 = 1 << 40;

/// A set of weekdays, Sunday as bit 0 to Saturday as bit 6 (as
/// `tzcore::civil::weekday` numbers them). The empty set is a one-shot alarm:
/// it fires the next time its `hh:mm` comes, whatever the day.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Days(u8);

impl Days {
    pub const NONE: Days = Days(0);
    pub const EVERY_DAY: Days = Days(0x7f);
    pub const WEEKDAYS: Days = Days(0b0011_1110);
    pub const WEEKEND: Days = Days(0b0100_0001);

    /// From a bit mask, Sunday as bit 0; a bit past Saturday is refused.
    pub const fn from_bits(bits: u8) -> Result<Days, Error> {
        if bits & 0x80 != 0 {
            Err(Error::BadDays)
        } else {
            Ok(Days(bits))
        }
    }

    pub const fn bits(self) -> u8 {
        self.0
    }

    pub const fn contains(self, weekday: u8) -> bool {
        weekday < 7 && self.0 >> weekday & 1 == 1
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// A local time of day and the days it repeats on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Alarm {
    hour: u8,
    minute: u8,
    days: Days,
}

impl Alarm {
    /// An alarm at `hour`:`minute`, 0:00 to 23:59.
    pub const fn new(hour: u8, minute: u8, days: Days) -> Result<Alarm, Error> {
        if hour >= 24 || minute >= 60 {
            return Err(Error::BadTime);
        }
        Ok(Alarm { hour, minute, days })
    }

    pub const fn hour(&self) -> u8 {
        self.hour
    }

    pub const fn minute(&self) -> u8 {
        self.minute
    }

    pub const fn days(&self) -> Days {
        self.days
    }
}

/// The first moment the alarm fires strictly after `after` (UTC seconds) in
/// `zone`, or none for a moment out of range.
///
/// The alarm's day is the local date, so a time in a spring-forward gap fires
/// on its own date at the instant the clocks jumped (the first instant after
/// the gap), and a time in the repeated hour of a fall-back night fires at
/// its first coming, once: the second coming is never a candidate. Every
/// answer is found within the ten local dates from the day before `after`'s,
/// since a non-empty set holds a day in any seven.
pub fn next_fire(alarm: &Alarm, zone: &Zone, after: i64) -> Option<i64> {
    if !(-REACH..=REACH).contains(&after) {
        return None;
    }
    let (local, _) = zone.local(after);
    let today = days_from_civil(local.year, local.month, local.day);
    // From the day before: a zone's day can end after `after`'s UTC day.
    for date in today - 1..today + 9 {
        if !alarm.days.is_empty() && !alarm.days.contains(weekday(date)) {
            continue;
        }
        let (year, month, day) = civil_from_days(date);
        let wall = DateTime::date(year, month, day).at(alarm.hour, alarm.minute, 0);
        let utc = match zone.resolve(wall) {
            Resolved::Single(t) => t,
            Resolved::Ambiguous { earlier, .. } => earlier,
            Resolved::Gap { transition, .. } => transition,
        };
        if utc > after {
            return Some(utc);
        }
    }
    None
}

/// When a snooze of `minutes` pressed at `now` rings again, given `done`
/// snoozes already and at most `max` allowed.
pub fn snooze(now: i64, minutes: u32, done: u8, max: u8) -> Result<i64, Error> {
    if minutes == 0 || minutes > MAX_SNOOZE_MINUTES {
        return Err(Error::BadSnooze);
    }
    if done >= max {
        return Err(Error::TooManySnoozes);
    }
    now.checked_add(i64::from(minutes) * 60)
        .ok_or(Error::OutOfRange)
}

/// An alarm being watched: it fires at most once per coming, however the
/// clock moves. The watch keeps the latest moment it was shown, so a clock
/// that steps back never rings an alarm twice, and a clock that jumps forward
/// (a suspend) rings once for the days it slept through, not once for each.
/// A one-shot alarm (no weekdays) rings once and then never again, except
/// through a snooze.
///
/// A `now` that is wrong and ahead (a clock read before it was set) is kept
/// as the latest moment, and the alarm cannot ring until the clock passes it
/// again: when the clock is corrected, the caller says so with
/// [`resync`](Self::resync).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlarmClock {
    alarm: Alarm,
    seen: i64,
    /// A one-shot has rung.
    spent: bool,
    /// When a snooze rings again.
    snoozed_until: Option<i64>,
    /// Snoozes taken since the alarm last rang by itself.
    snoozes: u8,
}

impl AlarmClock {
    /// Watches `alarm` from `now` on: a time already past is not rung.
    pub const fn new(alarm: Alarm, now: i64) -> AlarmClock {
        AlarmClock {
            alarm,
            seen: now,
            spent: false,
            snoozed_until: None,
            snoozes: 0,
        }
    }

    pub const fn alarm(&self) -> &Alarm {
        &self.alarm
    }

    /// The latest moment shown to the watch.
    pub const fn seen(&self) -> i64 {
        self.seen
    }

    /// A one-shot that has rung (a snooze may still be pending).
    pub const fn is_spent(&self) -> bool {
        self.spent
    }

    /// When the pending snooze rings, if there is one.
    pub const fn snoozed_until(&self) -> Option<i64> {
        self.snoozed_until
    }

    /// The clock was set: the watch takes `now` as the latest moment, later
    /// or earlier than what it had seen, and rings from there on. A spent
    /// one-shot stays spent, and a pending snooze stays.
    pub fn resync(&mut self, now: i64) {
        self.seen = now;
    }

    /// Snoozes the ring at `now` for `minutes`, at most `max` times between
    /// rings of the alarm itself; gives the moment it rings again.
    pub fn snooze(&mut self, now: i64, minutes: u32, max: u8) -> Result<i64, Error> {
        let until = snooze(now, minutes, self.snoozes, max)?;
        self.snoozes += 1;
        self.snoozed_until = Some(until);
        Ok(until)
    }

    /// Shows the watch `now`: the moment the alarm (or its snooze) came due
    /// since the last look (the first, if it was due more than once: one ring
    /// for a sleep, not one a day), or none.
    pub fn poll(&mut self, zone: &Zone, now: i64) -> Option<i64> {
        if now <= self.seen {
            return None;
        }
        let from = self.seen;
        self.seen = now;
        let natural = if self.spent {
            None
        } else {
            next_fire(&self.alarm, zone, from).filter(|&t| t <= now)
        };
        let snoozed = self.snoozed_until.filter(|&t| t <= now && t > from);
        let ring = match (natural, snoozed) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        if ring.is_some() {
            if natural.is_some() {
                // The alarm itself rang: a new run of snoozes.
                self.snoozes = 0;
                self.spent = self.alarm.days.is_empty();
            }
            self.snoozed_until = None;
        }
        ring
    }
}
