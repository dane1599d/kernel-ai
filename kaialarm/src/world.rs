//! World clocks: a short list of zones with labels, each shown as the local
//! time, the offset from the person's own zone, and which day it is there
//! compared with here. Pure: the caller passes the UTC second and the
//! person's zone.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use tzcore::Zone;
use tzcore::civil::days_from_civil;

/// The most clocks in the list.
pub const MAX_CLOCKS: usize = 32;
/// The longest label or zone name, in bytes.
pub const MAX_LABEL: usize = 64;
/// The furthest moment (UTC seconds either side of the epoch) the list is
/// read at; one past it is read as this.
const REACH: i64 = 1 << 40;

/// Why the list refused a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorldError {
    /// Already [`MAX_CLOCKS`] clocks.
    Full,
    /// A clock with this zone name is already there.
    Duplicate,
    /// A label or a name over [`MAX_LABEL`] bytes.
    TooLong,
    /// An empty label or name, or one with a control character.
    BadText,
    /// No clock at that place in the list.
    NoSuchClock,
}

impl core::fmt::Display for WorldError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            WorldError::Full => "the list is full",
            WorldError::Duplicate => "that zone is already in the list",
            WorldError::TooLong => "a label or zone name is too long",
            WorldError::BadText => "a label or zone name is empty or has a control character",
            WorldError::NoSuchClock => "no clock there",
        })
    }
}

/// Which day it is there, compared with the person's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Day {
    Yesterday,
    Today,
    Tomorrow,
    /// Two or more days apart (+14 against -12 can be two): the days, signed.
    Other(i32),
}

impl Day {
    pub const fn from_diff(days: i64) -> Day {
        match days {
            -1 => Day::Yesterday,
            0 => Day::Today,
            1 => Day::Tomorrow,
            d if d < i32::MIN as i64 => Day::Other(i32::MIN),
            d if d > i32::MAX as i64 => Day::Other(i32::MAX),
            d => Day::Other(d as i32),
        }
    }

    /// "yesterday", "today", "tomorrow", "in 2 days", "3 days ago".
    pub fn text(self) -> String {
        match self {
            Day::Yesterday => "yesterday".into(),
            Day::Today => "today".into(),
            Day::Tomorrow => "tomorrow".into(),
            Day::Other(n) if n > 0 => format!("in {n} days"),
            Day::Other(n) => format!("{} days ago", n.unsigned_abs()),
        }
    }
}

/// One clock as it is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub name: &'a str,
    pub label: &'a str,
    pub hour: u8,
    pub minute: u8,
    /// How far ahead of the person's zone this one is now, in minutes
    /// (negative behind), as the two zones' rules have it at this moment.
    pub offset_minutes: i32,
    pub day: Day,
}

impl Row<'_> {
    /// "+5 h", "-3 h 30 min", "+12 h 45 min", "+45 min", "same time".
    pub fn offset_text(&self) -> String {
        offset_text(self.offset_minutes)
    }
}

/// An offset in minutes as the clock shows it.
pub fn offset_text(minutes: i32) -> String {
    if minutes == 0 {
        return "same time".into();
    }
    let sign = if minutes < 0 { '-' } else { '+' };
    let (h, m) = (minutes.unsigned_abs() / 60, minutes.unsigned_abs() % 60);
    match (h, m) {
        (0, m) => format!("{sign}{m} min"),
        (h, 0) => format!("{sign}{h} h"),
        (h, m) => format!("{sign}{h} h {m} min"),
    }
}

struct Clock {
    name: String,
    label: String,
    zone: Zone,
}

/// The list of world clocks.
#[derive(Default)]
pub struct WorldClocks {
    clocks: Vec<Clock>,
}

fn check(s: &str) -> Result<(), WorldError> {
    if s.len() > MAX_LABEL {
        return Err(WorldError::TooLong);
    }
    if s.trim().is_empty() || s.chars().any(char::is_control) {
        return Err(WorldError::BadText);
    }
    Ok(())
}

impl WorldClocks {
    pub fn new() -> WorldClocks {
        WorldClocks::default()
    }

    pub fn len(&self) -> usize {
        self.clocks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.clocks.is_empty()
    }

    /// The name and label at `i`.
    pub fn get(&self, i: usize) -> Option<(&str, &str)> {
        self.clocks
            .get(i)
            .map(|c| (c.name.as_str(), c.label.as_str()))
    }

    /// Adds a clock at the end: `name` is the zone's name as the caller knows
    /// it (`Europe/Berlin`), which must not be in the list already (compared
    /// without regard to ASCII case and surrounding spaces); `label` is what
    /// is shown. Text over [`MAX_LABEL`] bytes is refused before anything is
    /// copied. Returns its place.
    pub fn add(&mut self, name: &str, label: &str, zone: Zone) -> Result<usize, WorldError> {
        check(name)?;
        check(label)?;
        if self.clocks.len() >= MAX_CLOCKS {
            return Err(WorldError::Full);
        }
        let key = name.trim();
        if self
            .clocks
            .iter()
            .any(|c| c.name.trim().eq_ignore_ascii_case(key))
        {
            return Err(WorldError::Duplicate);
        }
        self.clocks.push(Clock {
            name: name.trim().into(),
            label: label.trim().into(),
            zone,
        });
        Ok(self.clocks.len() - 1)
    }

    /// Takes the clock at `i` out; the ones after it move up.
    pub fn remove(&mut self, i: usize) -> Result<(), WorldError> {
        if i >= self.clocks.len() {
            return Err(WorldError::NoSuchClock);
        }
        self.clocks.remove(i);
        Ok(())
    }

    /// Moves the clock at `from` to place `to` (past the end is the end;
    /// the same place is no change).
    pub fn move_to(&mut self, from: usize, to: usize) -> Result<usize, WorldError> {
        if from >= self.clocks.len() {
            return Err(WorldError::NoSuchClock);
        }
        let to = to.min(self.clocks.len() - 1);
        let c = self.clocks.remove(from);
        self.clocks.insert(to, c);
        Ok(to)
    }

    pub fn clear(&mut self) {
        self.clocks.clear();
    }

    /// Every clock as it is at `utc` seconds, for a person in `home`: the
    /// local time there, the offset from `home` now (daylight saving
    /// included, so it changes on the day either zone changes) and the day.
    pub fn rows(&self, home: &Zone, utc: i64) -> Vec<Row<'_>> {
        let utc = utc.clamp(-REACH, REACH);
        let (here, here_kind) = home.local(utc);
        let here_day = days_from_civil(here.year, here.month, here.day);
        self.clocks
            .iter()
            .map(|c| {
                let (there, kind) = c.zone.local(utc);
                let day = days_from_civil(there.year, there.month, there.day);
                Row {
                    name: &c.name,
                    label: &c.label,
                    hour: there.hour,
                    minute: there.minute,
                    offset_minutes: ((i64::from(kind.offset) - i64::from(here_kind.offset)) / 60)
                        as i32,
                    day: Day::from_diff(day - here_day),
                }
            })
            .collect()
    }
}
