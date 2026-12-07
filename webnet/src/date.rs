//! `HTTP-date` (RFC 9110 5.6.7): the one format a sender writes, IMF-fixdate,
//! and the two obsolete ones a recipient must still read, RFC 850 and asctime.
//! A date is whole seconds since the Unix epoch; one before 1970 or past year
//! 9999 is not a date here.

/// Days from 1970-01-01 to the given civil date (proleptic Gregorian).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn month_days(y: i64, m: i64) -> i64 {
    match m {
        2 if leap(y) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const DAYS_SHORT: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const DAYS_LONG: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

fn month(s: &str) -> Option<i64> {
    MONTHS
        .iter()
        .position(|m| m.eq_ignore_ascii_case(s))
        .map(|i| i as i64 + 1)
}

fn digits(s: &str, len: usize) -> Option<i64> {
    if s.len() != len || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// `HH:MM:SS`.
fn clock(s: &str) -> Option<i64> {
    let mut it = s.split(':');
    let (h, m, sec) = (
        digits(it.next()?, 2)?,
        digits(it.next()?, 2)?,
        digits(it.next()?, 2)?,
    );
    if it.next().is_some() || h > 23 || m > 59 || sec > 60 {
        return None;
    }
    Some(h * 3600 + m * 60 + sec)
}

fn make(y: i64, m: i64, d: i64, secs: i64) -> Option<u64> {
    if !(1970..=9999).contains(&y) || d < 1 || d > month_days(y, m) {
        return None;
    }
    u64::try_from(days_from_civil(y, m, d) * 86_400 + secs).ok()
}

/// A date read from `s`, in any of the three formats. `now` settles RFC 850's
/// two-digit year: one more than 50 years ahead of `now` is the century before
/// (RFC 9110 5.6.7).
pub fn parse(s: &str, now: u64) -> Option<u64> {
    let s = s.trim_matches(|c| c == ' ' || c == '\t');
    if s.len() > 64 || !s.is_ascii() {
        return None;
    }
    imf(s).or_else(|| rfc850(s, now)).or_else(|| asctime(s))
}

/// `Sun, 06 Nov 1994 08:49:37 GMT`.
fn imf(s: &str) -> Option<u64> {
    let p: alloc::vec::Vec<&str> = s.split(' ').collect();
    let [day, d, mon, y, time, gmt] = p[..] else {
        return None;
    };
    let day = day.strip_suffix(',')?;
    if !DAYS_SHORT.iter().any(|n| n.eq_ignore_ascii_case(day)) || gmt != "GMT" {
        return None;
    }
    make(digits(y, 4)?, month(mon)?, digits(d, 2)?, clock(time)?)
}

/// `Sunday, 06-Nov-94 08:49:37 GMT`.
fn rfc850(s: &str, now: u64) -> Option<u64> {
    let p: alloc::vec::Vec<&str> = s.split(' ').collect();
    let [day, date, time, gmt] = p[..] else {
        return None;
    };
    let day = day.strip_suffix(',')?;
    if !DAYS_LONG.iter().any(|n| n.eq_ignore_ascii_case(day)) || gmt != "GMT" {
        return None;
    }
    let mut it = date.split('-');
    let (d, mon, yy) = (it.next()?, it.next()?, it.next()?);
    if it.next().is_some() {
        return None;
    }
    let yy = digits(yy, 2)?;
    let now_year = 1970 + i64::try_from(now / 31_556_952).ok()?;
    let mut year = now_year / 100 * 100 + yy;
    if year > now_year + 50 {
        year -= 100;
    }
    make(year, month(mon)?, digits(d, 2)?, clock(time)?)
}

/// `Sun Nov  6 08:49:37 1994`: the day is two characters, a space for one digit.
fn asctime(s: &str) -> Option<u64> {
    let p: alloc::vec::Vec<&str> = s.split(' ').filter(|x| !x.is_empty()).collect();
    let [day, mon, d, time, y] = p[..] else {
        return None;
    };
    if !DAYS_SHORT.iter().any(|n| n.eq_ignore_ascii_case(day)) || d.len() > 2 {
        return None;
    }
    let d: i64 = d
        .parse()
        .ok()
        .filter(|_| d.bytes().all(|b| b.is_ascii_digit()))?;
    make(digits(y, 4)?, month(mon)?, d, clock(time)?)
}
