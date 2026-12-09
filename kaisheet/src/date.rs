//! Dates: a serial number through the 1900 or 1904 base, and which number
//! formats are dates.

/// A date and time as a sheet shows one. In the 1900 base, serial 0 is
/// 1900-01-00 (a time alone) and serial 60 is 1900-02-29, a day that never
/// was: Excel inherited it from Lotus 1-2-3, and every serial after it counts
/// that day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

/// Days from 1970-01-01 to the civil date (proleptic Gregorian).
const fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date of `z` days from 1970-01-01.
fn civil_from_days(z: i64) -> (i64, u8, u8) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// The most days past the base a serial may be (9999-12-31).
const LAST_YEAR: i64 = 9999;

/// `serial` as a date and time, to the nearest second; `None` for a serial
/// that is negative, not a number, or past 9999-12-31 (2958465 in the 1900
/// base).
pub fn serial_to_datetime(serial: f64, date1904: bool) -> Option<DateTime> {
    if !serial.is_finite() || !(0.0..1e9).contains(&serial) {
        return None;
    }
    // Positive, so truncating is flooring, and adding a half rounds.
    let mut whole = serial as i64;
    let mut secs = ((serial - whole as f64) * 86_400.0 + 0.5) as i64;
    if secs == 86_400 {
        whole += 1;
        secs = 0;
    }
    let (year, month, day) = if date1904 {
        civil_from_days(days_from_civil(1904, 1, 1) + whole)
    } else {
        match whole {
            0 => (1900, 1, 0),
            60 => (1900, 2, 29),
            1..=59 => civil_from_days(days_from_civil(1899, 12, 31) + whole),
            _ => civil_from_days(days_from_civil(1899, 12, 30) + whole),
        }
    };
    if year > LAST_YEAR {
        return None;
    }
    Some(DateTime {
        year: year as u16,
        month,
        day,
        hour: (secs / 3600) as u8,
        minute: (secs % 3600 / 60) as u8,
        second: (secs % 60) as u8,
    })
}

/// Whether the built-in number format `id` is a date or time.
pub(crate) fn builtin_is_date(id: u32) -> bool {
    matches!(id, 14..=22 | 27..=36 | 45..=47 | 50..=58)
}

/// Whether a custom format code shows a date or time: a `y`, `d`, `m`, `h` or
/// `s` outside quotes, escapes and brackets (except `[h]`, `[m]` and `[s]`,
/// which count elapsed time), in the first section.
pub(crate) fn code_is_date(code: &str) -> bool {
    let mut chars = code.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ';' => return false,
            '"' => {
                for q in chars.by_ref() {
                    if q == '"' {
                        break;
                    }
                }
            }
            '\\' | '_' | '*' => {
                chars.next();
            }
            '[' => {
                let mut inner = alloc::string::String::new();
                for q in chars.by_ref() {
                    if q == ']' {
                        break;
                    }
                    inner.push(q);
                }
                let lower = inner.to_ascii_lowercase();
                let elapsed = !lower.is_empty()
                    && lower.chars().all(|x| x == lower.as_bytes()[0] as char)
                    && matches!(lower.as_bytes()[0], b'h' | b'm' | b's');
                if elapsed {
                    return true;
                }
            }
            c if matches!(c.to_ascii_lowercase(), 'y' | 'd' | 'm' | 'h' | 's') => return true,
            _ => {}
        }
    }
    false
}
