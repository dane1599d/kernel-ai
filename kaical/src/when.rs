//! Dates, date-times and durations (RFC 5545 3.3), and a wall clock put on
//! the timeline through [`tzcore`].

use crate::Error;
use alloc::string::String;
use tzcore::civil::{DAY, month_days};
use tzcore::{DateTime, Zone};

/// The zones the caller has: by `TZID`, and the one a floating time or a date
/// is read in (the person's own; none reads them as UTC).
pub trait Zones {
    fn zone(&self, tzid: &str) -> Option<&Zone>;
    fn local(&self) -> Option<&Zone> {
        None
    }
}

/// A time as a file gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum When {
    /// A date alone (`VALUE=DATE`): an all-day event.
    Date(DateTime),
    /// A wall clock in no zone: the person's own.
    Floating(DateTime),
    /// `…Z`.
    Utc(DateTime),
    /// A wall clock in the zone `TZID` names.
    Zoned { tzid: String, wall: DateTime },
}

/// Where a wall clock is read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tz {
    Utc,
    Local,
    Named(String),
}

impl When {
    pub fn wall(&self) -> DateTime {
        match self {
            Self::Date(w) | Self::Floating(w) | Self::Utc(w) => *w,
            Self::Zoned { wall, .. } => *wall,
        }
    }

    pub fn tz(&self) -> Tz {
        match self {
            Self::Utc(_) => Tz::Utc,
            Self::Date(_) | Self::Floating(_) => Tz::Local,
            Self::Zoned { tzid, .. } => Tz::Named(tzid.clone()),
        }
    }

    pub fn all_day(&self) -> bool {
        matches!(self, Self::Date(_))
    }

    /// The moment, in seconds from the epoch.
    pub fn utc(&self, zones: &dyn Zones) -> Result<i64, Error> {
        resolve(&self.tz(), self.wall(), zones)
    }
}

/// The wall clock `wall` read in `tz`, as UTC seconds: a time that came
/// twice is the earlier, and one that never came is moved on by the gap.
pub fn resolve(tz: &Tz, wall: DateTime, zones: &dyn Zones) -> Result<i64, Error> {
    match tz {
        Tz::Utc => Ok(wall.seconds()),
        Tz::Local => Ok(match zones.local() {
            Some(zone) => zone.resolve(wall).compatible(),
            None => wall.seconds(),
        }),
        Tz::Named(tzid) => zones
            .zone(tzid)
            .map(|zone| zone.resolve(wall).compatible())
            .ok_or_else(|| Error::UnknownZone(tzid.clone())),
    }
}

fn digits(s: &str) -> Option<u32> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok())?
}

/// `YYYYMMDD`.
pub fn date(s: &str, line: usize) -> Result<DateTime, Error> {
    let bad = Error::Bad {
        line,
        why: "a date that is not YYYYMMDD",
    };
    let (Some(year), Some(month), Some(day)) = (
        s.get(0..4).and_then(digits),
        s.get(4..6).and_then(digits),
        s.get(6..8).and_then(digits),
    ) else {
        return Err(bad);
    };
    if s.len() != 8 || !(1..=12).contains(&month) {
        return Err(bad);
    }
    let (year, month) = (year as i32, month as u8);
    if day == 0 || day > u32::from(month_days(year, month)) {
        return Err(bad);
    }
    Ok(DateTime::date(year, month, day as u8))
}

/// `YYYYMMDDTHHMMSS`, a trailing `Z` read apart by the caller; a leap second
/// reads as `:59`.
pub fn date_time(s: &str, line: usize) -> Result<DateTime, Error> {
    let bad = Error::Bad {
        line,
        why: "a time that is not YYYYMMDDTHHMMSS",
    };
    let (d, t) = s.split_once('T').ok_or(bad.clone())?;
    let day = date(d, line)?;
    let (Some(h), Some(m), Some(sec)) = (
        t.get(0..2).and_then(digits),
        t.get(2..4).and_then(digits),
        t.get(4..6).and_then(digits),
    ) else {
        return Err(bad);
    };
    if t.len() != 6 || h > 23 || m > 59 || sec > 60 {
        return Err(bad);
    }
    Ok(day.at(h as u8, m as u8, sec.min(59) as u8))
}

/// A DTSTART-like value with its `VALUE` and `TZID` parameters.
pub fn value(text: &str, is_date: bool, tzid: Option<&str>, line: usize) -> Result<When, Error> {
    if is_date {
        return date(text, line).map(When::Date);
    }
    if let Some(utc) = text.strip_suffix('Z') {
        return date_time(utc, line).map(When::Utc);
    }
    let wall = date_time(text, line)?;
    Ok(match tzid {
        Some(tzid) => When::Zoned {
            tzid: String::from(tzid),
            wall,
        },
        None => When::Floating(wall),
    })
}

/// A duration (`P15DT5H0M20S`, `P7W`, `-PT15M`): whole days (nominal, so a
/// day across a daylight-saving change keeps its wall clock) and seconds.
pub fn duration(s: &str, line: usize) -> Result<(i64, i64), Error> {
    let bad = Error::Bad {
        line,
        why: "a duration that is not one",
    };
    let (sign, rest) = match s.as_bytes().first() {
        Some(b'-') => (-1, &s[1..]),
        Some(b'+') => (1, &s[1..]),
        _ => (1, s),
    };
    let mut rest = rest.strip_prefix('P').ok_or(bad.clone())?;
    let (mut days, mut secs, mut time, mut any) = (0i64, 0i64, false, false);
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('T') {
            if time {
                return Err(bad);
            }
            (time, rest) = (true, after);
            continue;
        }
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .ok_or(bad.clone())?;
        let n: i64 = rest[..end].parse().map_err(|_| bad.clone())?;
        let n = n.min(1 << 40);
        let unit = rest.as_bytes()[end];
        match (time, unit) {
            (false, b'W') => days += n * 7,
            (false, b'D') => days += n,
            (true, b'H') => secs += n * 3600,
            (true, b'M') => secs += n * 60,
            (true, b'S') => secs += n,
            _ => return Err(bad),
        }
        any = true;
        rest = &rest[end + 1..];
    }
    if !any {
        return Err(bad);
    }
    Ok((sign * days, sign * secs))
}

/// `wall` and `days` later, the same clock.
pub fn plus_days(wall: DateTime, days: i64) -> DateTime {
    DateTime::from_seconds(wall.seconds() + days * DAY)
}
