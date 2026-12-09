//! kaical, `.ics` and `.vcf` reading and writing (P6 plan W-3, the host half):
//! an RFC 5545 iCalendar reader with RRULE expanded over a window, an RFC 6350
//! vCard reader, and a writer for both ([`write`]) whose files the readers
//! read back. Both unfold lines and unescape text, and both read a file only
//! under [`Limits`]: an oversized file, too many properties, events or cards,
//! nesting too deep, a bad escape, or a recurrence that would expand without
//! end is an [`Error`], never a panic or a hang.
//!
//! Times with a `TZID` go through [`tzcore`]: the caller gives the zones
//! ([`Zones`]), so no tz data is in this crate. A recurrence keeps its wall
//! clock across a daylight-saving change (9:00 stays 9:00), and a time in a
//! spring-forward gap is moved on by it, as tzcore resolves it. `VTIMEZONE`
//! blocks are skipped: a `TZID` names a zone the caller has, or the event is
//! reported in [`Expansion::skipped`].
//!
//! Not read: sub-daily `RRULE` frequencies, `BYYEARDAY`, `BYWEEKNO` and
//! `BYHOUR`/`BYMINUTE`/`BYSECOND`; an event with one shows its first
//! occurrence only, with the reason in [`Event::unsupported`]. vCard 2.1's
//! quoted-printable is refused.
//!
//! `no_std` with `alloc`.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod ical;
pub mod lines;
pub mod rrule;
pub mod vcard;
mod when;
pub mod write;

pub use ical::{Calendar, Event, Expansion, Instance, Window};
pub use vcard::{Address, Contact, Labeled};
pub use when::{When, Zones};
pub use write::{WriteError, Writer, ics, vcf};

use alloc::string::String;
use core::fmt;

/// What one file may take. The defaults hold a large real calendar and no
/// more; a caller may lower them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The file's bytes.
    pub max_bytes: usize,
    /// One unfolded line's bytes (an inline `ATTACH` or `PHOTO` is long).
    pub max_line: usize,
    /// Content lines in the file.
    pub max_properties: usize,
    /// `VEVENT`s, or `VCARD`s.
    pub max_items: usize,
    /// `BEGIN` blocks open at once.
    pub max_depth: usize,
    /// Instances one expansion may return.
    pub max_instances: usize,
    /// Recurrence periods one rule may step through, found or not.
    pub max_periods: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_bytes: 4 << 20,
            max_line: 64 << 10,
            max_properties: 100_000,
            max_items: 10_000,
            max_depth: 8,
            max_instances: 10_000,
            max_periods: 200_000,
        }
    }
}

/// Why a file was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The file is past [`Limits::max_bytes`].
    TooBig { bytes: usize, max: usize },
    /// The file is not UTF-8, or has a NUL.
    NotText,
    /// A line is past [`Limits::max_line`].
    LineTooLong { line: usize },
    /// More than the limit of this: `what`.
    TooMany { what: &'static str, max: usize },
    /// `BEGIN` blocks nested past [`Limits::max_depth`].
    TooDeep { line: usize },
    /// `\` followed by something a TEXT value may not escape.
    BadEscape { line: usize },
    /// `BEGIN` and `END` that do not pair.
    Unbalanced { line: usize },
    /// Anything else wrong with a line or a value.
    Bad { line: usize, why: &'static str },
    /// A recurrence that does not end within the limits, or reaches no
    /// instance: `RRULE:FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=31`.
    Endless { uid: String },
    /// A `TZID` the caller has no zone for.
    UnknownZone(String),
    /// A kind of file this does not read (a vCard other than 3.0 or 4.0).
    Unsupported(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooBig { bytes, max } => {
                write!(
                    f,
                    "the file is {} KiB, past the {} KiB it may be",
                    bytes >> 10,
                    max >> 10
                )
            }
            Self::NotText => write!(f, "the file is not text"),
            Self::LineTooLong { line } => write!(f, "line {line} is too long"),
            Self::TooMany { what, max } => write!(f, "the file has more than {max} {what}"),
            Self::TooDeep { line } => write!(f, "line {line} nests too deep"),
            Self::BadEscape { line } => write!(f, "line {line} has an escape that is not one"),
            Self::Unbalanced { line } => write!(f, "line {line}: BEGIN and END do not pair"),
            Self::Bad { line, why } => write!(f, "line {line}: {why}"),
            Self::Endless { uid } => write!(f, "the repeat of {uid} does not end"),
            Self::UnknownZone(tzid) => write!(f, "no time zone named {tzid}"),
            Self::Unsupported(why) => write!(f, "{why}"),
        }
    }
}
