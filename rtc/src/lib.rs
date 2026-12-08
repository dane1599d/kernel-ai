//! The CMOS real-time clock (plan 6.6 L-1): the MC146818's time and date
//! registers read through [`Cmos`] and decoded to a checked [`DateTime`] and
//! Unix seconds. The kernel's port I/O is one [`Cmos`]; the tests' fake
//! registers are another.
//!
//! What the chip says is checked, not trusted:
//!
//! - Status register B says BCD or binary and 12-hour or 24-hour. A BCD byte
//!   with a nibble past 9 is [`Error::BadBcd`]; each field is checked against
//!   its range, the day against its month in its year (no 31 February), the
//!   12-hour hour against 1 to 12.
//! - The two-digit year needs a century, and nothing guesses one: either the
//!   FADT names the CMOS byte that holds it ([`Century::Register`], checked
//!   to be 19 to 21), or the caller states the window the year falls in
//!   ([`Century::Window`]).
//! - The chip updates its registers once a second, with update-in-progress
//!   (UIP) set in status register A meanwhile. Each read waits for UIP to
//!   clear, a bounded number of polls, and the registers are read until two
//!   reads in a row agree, a bounded number of times: a chip whose UIP
//!   never clears is [`Error::UpdateStuck`], one that never reads the same
//!   twice is [`Error::Unsettled`].
//!
//! The registers are taken as UTC, as the firmware the kernel boots on keeps
//! them (QEMU's `-rtc base=utc`); a machine that keeps local time reads
//! wrong by its offset until a network clock corrects it.
//!
//! Written from the MC146818A data sheet and ACPI 6.5 table 5.9 (the FADT's
//! CENTURY and IAPC_BOOT_ARCH).

#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

pub use tzcore::civil::DateTime;
use tzcore::civil::month_days;

/// The registers the clock reads (MC146818A register map).
pub mod reg {
    pub const SECONDS: u8 = 0x00;
    pub const MINUTES: u8 = 0x02;
    pub const HOURS: u8 = 0x04;
    pub const DAY: u8 = 0x07;
    pub const MONTH: u8 = 0x08;
    pub const YEAR: u8 = 0x09;
    pub const STATUS_A: u8 = 0x0A;
    pub const STATUS_B: u8 = 0x0B;
    /// The first byte of CMOS RAM past the clock's own registers: a century
    /// register the FADT names is at least this.
    pub const FIRST_RAM: u8 = 0x0E;
    /// The last byte of the standard 128-byte bank.
    pub const LAST_RAM: u8 = 0x7F;
}

/// Status register A: an update is in progress.
pub const UIP: u8 = 1 << 7;
/// Status register B: the hours are 24-hour (else 12-hour, PM in bit 7).
pub const HOURS_24: u8 = 1 << 1;
/// Status register B: the fields are binary (else BCD).
pub const BINARY: u8 = 1 << 2;
/// A 12-hour hour's PM bit.
pub const PM: u8 = 1 << 7;

/// Polls of UIP, [`POLL_US`] apart, before a read gives up: 20 ms in all,
/// ten times the longest update the data sheet allows.
pub const UIP_POLLS: u32 = 2_000;
pub const POLL_US: u32 = 10;
/// Reads before the registers must have read the same twice in a row.
pub const MAX_READS: u32 = 5;

/// The CMOS registers, as the host reaches them.
pub trait Cmos {
    /// The byte at CMOS index `index` (0 to 0x7F).
    fn read(&mut self, index: u8) -> u8;

    /// Waits about `us` microseconds.
    fn wait_us(&mut self, us: u32);
}

/// Where the century comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Century {
    /// The CMOS byte the FADT's CENTURY names, in the clock's BCD or binary.
    Register(u8),
    /// No century register: the two-digit year is taken to fall in the
    /// hundred years from this one (2000 for 2000 to 2099).
    Window(u16),
}

impl Century {
    /// The century the FADT's CENTURY index gives: its register when the
    /// index names a byte of CMOS RAM, else `window`.
    pub fn from_fadt(index: Option<u8>, window: u16) -> Self {
        match index {
            Some(at) if (reg::FIRST_RAM..=reg::LAST_RAM).contains(&at) => Century::Register(at),
            _ => Century::Window(window),
        }
    }
}

/// Why the clock was not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// A BCD byte with a nibble past 9.
    BadBcd(u8),
    BadSecond(u8),
    BadMinute(u8),
    /// An hour past 23, or a 12-hour hour of 0 or past 12.
    BadHour(u8),
    /// A day of 0, or past the days of its month in its year.
    BadDay(u8),
    BadMonth(u8),
    /// A two-digit year past 99 (a binary clock's).
    BadYear(u8),
    /// A century register below 19 or above 21.
    BadCentury(u8),
    /// A century register index that is not CMOS RAM (0x0E to 0x7F).
    BadCenturyIndex(u8),
    /// A window that does not start a hundred years from 1970 to 2100.
    BadWindow(u16),
    /// A date before 1970.
    BeforeEpoch(u16),
    /// UIP never cleared within [`UIP_POLLS`] polls.
    UpdateStuck,
    /// No two reads in a row agreed within [`MAX_READS`] reads.
    Unsettled,
}

impl Error {
    /// A short text for log lines.
    pub fn text(&self) -> &'static str {
        match self {
            Error::BadBcd(_) => "a BCD byte with a nibble past 9",
            Error::BadSecond(_) => "seconds past 59",
            Error::BadMinute(_) => "minutes past 59",
            Error::BadHour(_) => "an hour out of range",
            Error::BadDay(_) => "a day its month does not have",
            Error::BadMonth(_) => "a month out of range",
            Error::BadYear(_) => "a year past 99",
            Error::BadCentury(_) => "a century register out of range",
            Error::BadCenturyIndex(_) => "a century register that is not CMOS RAM",
            Error::BadWindow(_) => "a year window out of range",
            Error::BeforeEpoch(_) => "a date before 1970",
            Error::UpdateStuck => "update-in-progress never cleared",
            Error::Unsettled => "no two reads agreed",
        }
    }
}

/// The registers as read, before decoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Raw {
    pub second: u8,
    pub minute: u8,
    pub hour: u8,
    pub day: u8,
    pub month: u8,
    pub year: u8,
    /// The century register's byte, when one is read.
    pub century: Option<u8>,
    pub status_b: u8,
}

/// A decoded reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reading {
    /// The date and time, as UTC.
    pub time: DateTime,
    /// Seconds since 1970-01-01 UTC.
    pub unix: u64,
    /// The registers were binary, not BCD.
    pub binary: bool,
    /// The hours were 24-hour.
    pub hours_24: bool,
    pub century: Century,
}

/// A BCD byte's value, or `byte` itself when the clock is binary.
fn value(byte: u8, binary: bool) -> Result<u8, Error> {
    if binary {
        return Ok(byte);
    }
    let (high, low) = (byte >> 4, byte & 0xF);
    if high > 9 || low > 9 {
        return Err(Error::BadBcd(byte));
    }
    Ok(high * 10 + low)
}

fn within(field: u8, low: u8, high: u8, error: fn(u8) -> Error) -> Result<u8, Error> {
    match (low..=high).contains(&field) {
        true => Ok(field),
        false => Err(error(field)),
    }
}

/// The hour 0 to 23 from the hours register.
fn hour(byte: u8, binary: bool, hours_24: bool) -> Result<u8, Error> {
    if hours_24 {
        return within(value(byte, binary)?, 0, 23, Error::BadHour);
    }
    let hour = within(value(byte & !PM, binary)?, 1, 12, Error::BadHour)?;
    Ok(match (hour, byte & PM != 0) {
        (12, false) => 0,
        (12, true) => 12,
        (hour, false) => hour,
        (hour, true) => hour + 12,
    })
}

/// Decodes `raw`, with its century from `century`.
pub fn decode(raw: &Raw, century: Century) -> Result<Reading, Error> {
    let binary = raw.status_b & BINARY != 0;
    let hours_24 = raw.status_b & HOURS_24 != 0;
    let second = within(value(raw.second, binary)?, 0, 59, Error::BadSecond)?;
    let minute = within(value(raw.minute, binary)?, 0, 59, Error::BadMinute)?;
    let hour = hour(raw.hour, binary, hours_24)?;
    let month = within(value(raw.month, binary)?, 1, 12, Error::BadMonth)?;
    let two = within(value(raw.year, binary)?, 0, 99, Error::BadYear)?;
    let year = match century {
        Century::Register(at) => {
            if !(reg::FIRST_RAM..=reg::LAST_RAM).contains(&at) {
                return Err(Error::BadCenturyIndex(at));
            }
            let byte = raw.century.ok_or(Error::BadCenturyIndex(at))?;
            let hundreds = value(byte, binary)?;
            if !(19..=21).contains(&hundreds) {
                return Err(Error::BadCentury(byte));
            }
            u16::from(hundreds) * 100 + u16::from(two)
        }
        Century::Window(first) => {
            if !(1970..=2100).contains(&first) {
                return Err(Error::BadWindow(first));
            }
            let year = first - first % 100 + u16::from(two);
            if year < first { year + 100 } else { year }
        }
    };
    if year < 1970 {
        return Err(Error::BeforeEpoch(year));
    }
    let day = value(raw.day, binary)?;
    within(day, 1, month_days(i32::from(year), month), Error::BadDay)?;
    let time = DateTime::date(i32::from(year), month, day).at(hour, minute, second);
    Ok(Reading {
        time,
        // Not before 1970, so not negative.
        unix: time.seconds() as u64,
        binary,
        hours_24,
        century,
    })
}

/// Waits for UIP to clear.
fn settle(cmos: &mut impl Cmos) -> Result<(), Error> {
    for _ in 0..UIP_POLLS {
        if cmos.read(reg::STATUS_A) & UIP == 0 {
            return Ok(());
        }
        cmos.wait_us(POLL_US);
    }
    Err(Error::UpdateStuck)
}

/// One read of every register `century` needs, once UIP is clear.
fn snapshot(cmos: &mut impl Cmos, century: Century) -> Result<Raw, Error> {
    settle(cmos)?;
    Ok(Raw {
        second: cmos.read(reg::SECONDS),
        minute: cmos.read(reg::MINUTES),
        hour: cmos.read(reg::HOURS),
        day: cmos.read(reg::DAY),
        month: cmos.read(reg::MONTH),
        year: cmos.read(reg::YEAR),
        century: match century {
            Century::Register(at) if (reg::FIRST_RAM..=reg::LAST_RAM).contains(&at) => {
                Some(cmos.read(at))
            }
            _ => None,
        },
        status_b: cmos.read(reg::STATUS_B),
    })
}

/// Reads the clock: the registers until two reads in a row agree, then
/// decoded. At most [`MAX_READS`] reads, each after at most [`UIP_POLLS`]
/// polls of UIP.
pub fn read(cmos: &mut impl Cmos, century: Century) -> Result<Reading, Error> {
    if let Century::Register(at) = century
        && !(reg::FIRST_RAM..=reg::LAST_RAM).contains(&at)
    {
        return Err(Error::BadCenturyIndex(at));
    }
    let mut last = snapshot(cmos, century)?;
    for _ in 1..MAX_READS {
        let next = snapshot(cmos, century)?;
        if next == last {
            return decode(&next, century);
        }
        last = next;
    }
    Err(Error::Unsettled)
}

#[cfg(test)]
mod tests;
