//! Writing the clock (plan 6.6 L-1), so a time the network gave survives a
//! reboot. In the MC146818's order:
//!
//! 1. The time is encoded first, and nothing is written if it cannot be: a
//!    year the century register cannot hold (19 to 21, from 1970), or, with
//!    no register, one outside the caller's hundred-year window, which a
//!    read would take for another year; a century index that is not CMOS
//!    RAM.
//! 2. UIP is waited for, as a read waits, a bounded number of polls.
//! 3. SET goes on in status register B: the chip stops updating.
//! 4. The fields are written in the chip's own mode, BCD or binary and 12- or
//!    24-hour, as status register B already says; the mode is not changed.
//!    The century register is written only when the FADT names one.
//! 5. The fields are read back while SET still holds them, and compared.
//! 6. SET goes off, whatever the compare found: the clock runs again.
//!
//! A mismatch is [`SetError::Mismatch`]: a chip that ignored SET, or a
//! register that does not keep what was written. Nothing is retried.
//!
//! The registers are written as UTC, as [`crate::read`] takes them.

use crate::{BINARY, Century, Cmos, DateTime, Error, HOURS_24, PM, Raw, reg};
use tzcore::civil::days_from_civil;

/// Status register B: SET, which stops the chip's updates while the time is
/// written.
pub const SET: u8 = 1 << 7;

/// CMOS registers that can be written too.
pub trait CmosWrite: Cmos {
    /// Writes `value` to CMOS index `index` (0 to 0x7F).
    fn write(&mut self, index: u8, value: u8);
}

/// Why the clock was not written, or not as asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetError {
    /// UIP never cleared, or the century index or window is bad; nothing
    /// was written.
    Clock(Error),
    /// The year cannot be written so a read gives it back: outside 1970 to
    /// 2199 with a century register, outside the window without one (2200
    /// for any time past 2199). Nothing was written.
    Year(i32),
    /// Register `at` read back `read`, not the `wrote` written. SET was
    /// cleared again.
    Mismatch { at: u8, wrote: u8, read: u8 },
}

impl core::fmt::Display for SetError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match *self {
            SetError::Clock(error) => write!(f, "{error}"),
            SetError::Year(year) => {
                write!(f, "a year the clock cannot hold ({year})")
            }
            SetError::Mismatch { at, wrote, read } => write!(
                f,
                "CMOS {at:#04x} read back {read:#04x}, not the {wrote:#04x} written"
            ),
        }
    }
}

/// `n` (0 to 99) as the chip keeps it.
fn byte(n: u8, binary: bool) -> u8 {
    match binary {
        true => n,
        false => (n / 10) << 4 | (n % 10),
    }
}

/// The hour 0 to 23 as the hours register keeps it.
fn hour_byte(hour: u8, binary: bool, hours_24: bool) -> u8 {
    if hours_24 {
        return byte(hour, binary);
    }
    // 12-hour: midnight is 12 AM, noon 12 PM.
    let twelve = match hour % 12 {
        0 => 12,
        h => h,
    };
    let pm = if hour >= 12 { PM } else { 0 };
    byte(twelve, binary) | pm
}

/// The registers for `unix` (seconds since 1970) in the mode `status_b`
/// says, with the century byte when `century` names a register. Nothing is
/// written.
pub fn encode(unix: u64, status_b: u8, century: Century) -> Result<Raw, SetError> {
    // Past 2199 no century or window holds it; the year is said, not
    // computed, so a huge `unix` costs nothing.
    let last = days_from_civil(2200, 1, 1) * 86_400 - 1;
    let Some(seconds) = i64::try_from(unix).ok().filter(|&s| s <= last) else {
        return Err(SetError::Year(2200));
    };
    let time = DateTime::from_seconds(seconds);
    let year = time.year;
    let century_byte = match century {
        Century::Register { at, .. } => {
            if !(reg::FIRST_RAM..=reg::LAST_RAM).contains(&at) {
                return Err(SetError::Clock(Error::BadCenturyIndex(at)));
            }
            // A read takes 19 to 21 in the register, and no year before 1970.
            if !(1970..=2199).contains(&year) {
                return Err(SetError::Year(year));
            }
            Some((year / 100) as u8)
        }
        Century::Window(first) => {
            if !(1970..=2100).contains(&first) {
                return Err(SetError::Clock(Error::BadWindow(first)));
            }
            if !(i32::from(first)..i32::from(first) + 100).contains(&year) {
                return Err(SetError::Year(year));
            }
            None
        }
    };
    let binary = status_b & BINARY != 0;
    let hours_24 = status_b & HOURS_24 != 0;
    Ok(Raw {
        second: byte(time.second, binary),
        minute: byte(time.minute, binary),
        hour: hour_byte(time.hour, binary, hours_24),
        day: byte(time.day, binary),
        month: byte(time.month, binary),
        year: byte((year % 100) as u8, binary),
        century: century_byte.map(|c| byte(c, binary)),
        status_b,
    })
}

/// The registers [`Raw`] holds, with their CMOS indexes: the century last.
fn fields(raw: &Raw, century: Century) -> [(u8, Option<u8>); 7] {
    let at = match century {
        Century::Register { at, .. } => at,
        Century::Window(_) => 0,
    };
    [
        (reg::SECONDS, Some(raw.second)),
        (reg::MINUTES, Some(raw.minute)),
        (reg::HOURS, Some(raw.hour)),
        (reg::DAY, Some(raw.day)),
        (reg::MONTH, Some(raw.month)),
        (reg::YEAR, Some(raw.year)),
        (at, raw.century),
    ]
}

/// Writes `unix` (seconds since 1970, UTC) to the clock, and the century to
/// its register when `century` names one; the registers written. See the
/// module for the order.
pub fn set(cmos: &mut impl CmosWrite, unix: u64, century: Century) -> Result<Raw, SetError> {
    // The mode is the chip's: read before anything is written, and kept.
    let status_b = cmos.read(reg::STATUS_B) & !SET;
    let raw = encode(unix, status_b, century)?;
    crate::settle(cmos).map_err(SetError::Clock)?;
    cmos.write(reg::STATUS_B, status_b | SET);
    let fields = fields(&raw, century);
    for (at, value) in fields {
        if let Some(value) = value {
            cmos.write(at, value);
        }
    }
    let mismatch = fields.iter().find_map(|&(at, value)| {
        let wrote = value?;
        let read = cmos.read(at);
        (read != wrote).then_some(SetError::Mismatch { at, wrote, read })
    });
    cmos.write(reg::STATUS_B, status_b);
    match mismatch {
        Some(error) => Err(error),
        None => Ok(raw),
    }
}

#[cfg(test)]
mod tests;
