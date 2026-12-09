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

/// What a number format shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shows {
    Date,
    Time,
    /// A date and a time.
    Both,
}

/// What a cell format does to a number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fmt {
    /// A plain number.
    Number,
    /// A date, a time, or both.
    When(Shows),
    /// Hours, minutes or seconds counted past their usual end (`[h]:mm`): a
    /// length of time, which stays a number.
    Elapsed,
}

/// What the built-in number format `id` is.
pub(crate) fn builtin_fmt(id: u32) -> Fmt {
    match id {
        14..=17 | 27..=31 | 36 | 50..=58 => Fmt::When(Shows::Date),
        18..=21 | 32..=35 | 45 | 47 => Fmt::When(Shows::Time),
        22 => Fmt::When(Shows::Both),
        46 => Fmt::Elapsed,
        _ => Fmt::Number,
    }
}

/// What a custom format code is, by its first section: a `y`, `d`, `e`, `g` or
/// `b` (and an `m` that is a month) outside quotes, escapes and brackets is a
/// date; an `h`, an `s`, an `AM/PM` and an `m` that follows an `h` or comes
/// before an `s` is a time; `[h]`, `[m]` and `[s]` are elapsed time. `General`
/// and the `E+` of a scientific format are not letters of it. A stray
/// unquoted letter of these in a number format reads as one, as it does in
/// Excel's own check.
pub(crate) fn code_fmt(code: &str) -> Fmt {
    let (mut date, mut time) = (false, false);
    // The letter before an `m` run, and whether one is waiting for the next.
    let (mut prev, mut before, mut pending) = (0u8, 0u8, false);
    let resolve = |before: u8, next: u8, date: &mut bool, time: &mut bool| match before == b'h'
        || next == b's'
    {
        true => *time = true,
        false => *date = true,
    };
    let mut it = code.char_indices();
    while let Some((i, c)) = it.next() {
        let rest = &code[i..];
        let starts = |w: &str| {
            rest.get(..w.len())
                .is_some_and(|x| x.eq_ignore_ascii_case(w))
        };
        match c {
            ';' => break,
            '"' => {
                for (_, q) in it.by_ref() {
                    if q == '"' {
                        break;
                    }
                }
            }
            '\\' | '_' | '*' => {
                it.next();
            }
            '[' => {
                let mut inner = alloc::string::String::new();
                for (_, q) in it.by_ref() {
                    if q == ']' {
                        break;
                    }
                    inner.push(q);
                }
                let l = inner.to_ascii_lowercase();
                let first = l.as_bytes().first().copied().unwrap_or(0);
                if matches!(first, b'h' | b'm' | b's') && l.bytes().all(|b| b == first) {
                    return Fmt::Elapsed;
                }
            }
            _ if starts("general") => {
                for _ in 0..6 {
                    it.next();
                }
            }
            _ if starts("am/pm") => {
                time = true;
                for _ in 0..4 {
                    it.next();
                }
            }
            _ if starts("a/p") => {
                time = true;
                for _ in 0..2 {
                    it.next();
                }
            }
            'e' | 'E' if rest[1..].starts_with(['+', '-']) => {}
            c => {
                let l = c.to_ascii_lowercase() as u8;
                if !c.is_ascii()
                    || !matches!(l, b'y' | b'd' | b'e' | b'g' | b'b' | b'h' | b's' | b'm')
                {
                    continue;
                }
                if l == b'm' {
                    if !pending {
                        (pending, before) = (true, prev);
                    }
                    continue;
                }
                if pending {
                    resolve(before, l, &mut date, &mut time);
                    pending = false;
                }
                match l {
                    b'h' | b's' => time = true,
                    _ => date = true,
                }
                prev = l;
            }
        }
    }
    if pending {
        resolve(before, 0, &mut date, &mut time);
    }
    match (date, time) {
        (true, true) => Fmt::When(Shows::Both),
        (true, false) => Fmt::When(Shows::Date),
        (false, true) => Fmt::When(Shows::Time),
        (false, false) => Fmt::Number,
    }
}

/// An ISO 8601 date (`2023-03-15`) or date and time (`2023-03-15T18:30:00`,
/// with fraction and `Z` allowed and dropped), as `t="d"` cells hold.
pub(crate) fn parse_iso(t: &str) -> Option<(DateTime, Shows)> {
    let b = t.as_bytes();
    let num = |from: usize, len: usize| -> Option<u32> {
        let d = b.get(from..from + len)?;
        d.iter()
            .all(u8::is_ascii_digit)
            .then(|| d.iter().fold(0, |n, &x| n * 10 + u32::from(x - b'0')))
    };
    let (year, month, day) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    if b.get(4) != Some(&b'-') || b.get(7) != Some(&b'-') {
        return None;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if day == 0 || day > days {
        return None;
    }
    let (mut hour, mut minute, mut second, mut shows) = (0, 0, 0, Shows::Date);
    if b.len() > 10 {
        if b[10] != b'T' || b.get(13) != Some(&b':') {
            return None;
        }
        (hour, minute) = (num(11, 2)?, num(14, 2)?);
        let mut end = 16;
        if b.get(16) == Some(&b':') {
            second = num(17, 2)?;
            end = 19;
            if b.get(19) == Some(&b'.') {
                let frac = b[20..].iter().take_while(|x| x.is_ascii_digit()).count();
                if frac == 0 {
                    return None;
                }
                end = 20 + frac;
            }
        }
        if &t[end..] != "Z" && end != b.len() {
            return None;
        }
        if hour > 23 || minute > 59 || second > 59 {
            return None;
        }
        shows = Shows::Both;
    }
    Some((
        DateTime {
            year: year as u16,
            month: month as u8,
            day: day as u8,
            hour: hour as u8,
            minute: minute as u8,
            second: second as u8,
        },
        shows,
    ))
}
