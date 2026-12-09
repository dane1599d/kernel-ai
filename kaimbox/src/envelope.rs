//! The envelope line that starts an mbox message: `From `, a sender, and a
//! date in asctime order (`Fri Jul  8 12:08:34 2011`, a zone before or
//! after the year allowed) or RFC 2822 order (`Sat, 3 Feb 2024 09:15:00
//! +0000`). The sender may be `-` (Thunderbird) or empty (two spaces). So
//! prose that holds a time and a year ("From 9:00 to 17:00 on 12 May 2025
//! …") is no envelope.

const WEEKDAYS: [&[u8]; 7] = [b"mon", b"tue", b"wed", b"thu", b"fri", b"sat", b"sun"];
const MONTHS: [&[u8]; 12] = [
    b"jan", b"feb", b"mar", b"apr", b"may", b"jun", b"jul", b"aug", b"sep", b"oct", b"nov", b"dec",
];

/// Whether `line` is an envelope line. A NUL in it makes it none.
pub fn envelope(line: &[u8]) -> bool {
    let Some(rest) = line.strip_prefix(b"From ") else {
        return false;
    };
    if rest.contains(&0) {
        return false;
    }
    // The longest envelope is a sender and 8 date tokens: more is no
    // envelope, and is not read further.
    let mut tokens: [&[u8]; 10] = [&[]; 10];
    let mut count = 0;
    for token in rest
        .split(|b| matches!(b, b' ' | b'\t'))
        .filter(|t| !t.is_empty())
    {
        if count == tokens.len() {
            return false;
        }
        tokens[count] = token;
        count += 1;
    }
    let tokens = &tokens[..count];
    // `From  Mon …`: an empty sender, so the date starts at once.
    let date = match rest.first() {
        Some(b' ' | b'\t') => tokens,
        _ => tokens.get(1..).unwrap_or(&[]),
    };
    asctime(date) || rfc2822(date)
}

fn word_in(token: &[u8], words: &[&[u8]]) -> bool {
    words.iter().any(|w| token.eq_ignore_ascii_case(w))
}

fn weekday(token: &[u8]) -> bool {
    word_in(token.strip_suffix(b",").unwrap_or(token), &WEEKDAYS)
}

fn month(token: &[u8]) -> bool {
    word_in(token, &MONTHS)
}

fn digits(token: &[u8], len: core::ops::RangeInclusive<usize>) -> bool {
    len.contains(&token.len()) && token.iter().all(u8::is_ascii_digit)
}

fn day(token: &[u8]) -> bool {
    digits(token, 1..=2)
}

fn year(token: &[u8]) -> bool {
    digits(token, 4..=4)
}

/// `h:mm`, `hh:mm`, or either with `:ss`.
fn time(token: &[u8]) -> bool {
    let mut parts = token.split(|&b| b == b':');
    let (Some(h), Some(m)) = (parts.next(), parts.next()) else {
        return false;
    };
    let s = parts.next();
    parts.next().is_none()
        && digits(h, 1..=2)
        && digits(m, 2..=2)
        && s.is_none_or(|s| digits(s, 2..=2))
}

/// A zone: `+0000`, `-0500`, or a name of 1 to 5 letters (`Z`, `UTC`,
/// `CEST`, `AEST`).
fn zone(token: &[u8]) -> bool {
    match token.split_first() {
        Some((b'+' | b'-', rest)) => digits(rest, 4..=4),
        _ => (1..=5).contains(&token.len()) && token.iter().all(u8::is_ascii_alphabetic),
    }
}

/// A zone before the year, where a word of prose could stand: a numeric
/// offset, `UT`, `Z`, or a name of 3 to 5 letters. The trade-off, said:
/// prose with a 3-5 letter word before the year, or any 1-5 letter word
/// after it, still reads as an envelope (`From a Mon Jan 1 00:00:00 and
/// 2024`); a body `From ` line splits only after a blank line anyway (in mboxrd,
/// which quotes body `From ` lines, without one too).
fn zone_before_year(token: &[u8]) -> bool {
    if token.eq_ignore_ascii_case(b"ut") || token.eq_ignore_ascii_case(b"z") {
        return true;
    }
    match token.split_first() {
        Some((b'+' | b'-', rest)) => digits(rest, 4..=4),
        _ => (3..=5).contains(&token.len()) && token.iter().all(u8::is_ascii_alphabetic),
    }
}

/// `[Www] Mmm d hh:mm[:ss] [zone] yyyy [zone]`: at most one zone before
/// the year.
fn asctime(t: &[&[u8]]) -> bool {
    let mut i = usize::from(t.first().is_some_and(|w| weekday(w)));
    for check in [month, day, time] {
        if !t.get(i).is_some_and(|w| check(w)) {
            return false;
        }
        i += 1;
    }
    i += usize::from(t.get(i).is_some_and(|w| zone_before_year(w)));
    if !t.get(i).is_some_and(|w| year(w)) {
        return false;
    }
    i += 1;
    i += usize::from(t.get(i).is_some_and(|w| zone(w)));
    i == t.len()
}

/// `[Www,] d Mmm yyyy hh:mm[:ss] [zone]`.
fn rfc2822(t: &[&[u8]]) -> bool {
    let mut i = usize::from(t.first().is_some_and(|w| weekday(w)));
    for check in [day, month, year, time] {
        if !t.get(i).is_some_and(|w| check(w)) {
            return false;
        }
        i += 1;
    }
    i += usize::from(t.get(i).is_some_and(|w| zone(w)));
    i == t.len()
}

#[cfg(test)]
mod tests {
    use super::envelope;

    #[test]
    fn envelopes_read_in_asctime_and_rfc_2822_order() {
        for line in [
            &b"From MAILER-DAEMON Fri Jul  8 12:08:34 2011"[..],
            b"From a@b.example Mon Jan 1 0:00 1999",
            b"From - Mon Jan  1 00:00:00 2024",
            b"From  Mon Jan  1 00:00:00 2024",
            b"From 123@xxx Mon Jan 01 00:00:00 +0000 2024",
            b"From a@b Mon Jan 01 00:00:00 2024 UTC",
            b"From a@b Mon Jan 01 00:00:00 UT 2024",
            b"From a@b Mon Jan 01 00:00:00 Z 2024",
            b"From a@b Mon Jan 01 00:00:00 CEST 2024",
            b"From a@b Mon Jan 01 00:00:00 2024 CEST",
            b"From a@b Mon, 1 Jan 2024 00:00:00 CEST",
            b"From a@b Mon Jan 01 00:00:00 JST 2024",
            b"From a@b Mon Jan 01 00:00:00 2024 JST",
            b"From a@b Mon, 1 Jan 2024 00:00:00 JST",
            b"From a@b Mon Jan 01 00:00:00 AEST 2024",
            b"From a@b Mon Jan 01 00:00:00 2024 AEST",
            b"From a@b Mon, 1 Jan 2024 00:00:00 AEST",
            b"From a@b Mon Jan 01 00:00:00 MSK 2024",
            b"From a@b Mon Jan 01 00:00:00 2024 MSK",
            b"From a@b Mon, 1 Jan 2024 00:00:00 MSK",
            b"From a@b Sat, 3 Feb 2024 09:15:00 +0000",
            b"From a@b 3 Feb 2024 09:15",
        ] {
            assert!(envelope(line), "{line:?}");
        }
        for line in [
            &b"From the start, we knew"[..],
            b"From 9:00 to 17:00 on 12 May 2025 the office is shut",
            b"From a@b we met on Mon Jan 1 12:00 2024 and talked",
            b"From: a@b",
            b"From  ",
            b"From a@b Fri Jul 8 2011",
            b"From a@b Fri Jul 8 12:08",
            b"From a@b Fri Jul 8 12:8 2011",
            b"From a@b Fri Jul 8 12:08:34 2011\0",
            b"From a@b Fri Foo 8 12:08:34 2011",
            b"From a@b Mon Jan 1 12:00 MEET ME 2024",
            b"From a@b Mon Jan 1 12:00 UTC UTC 2024",
            b"From a@b Mon Jan 1 12:00 on 2024",
            b"From a b c d e f g h i j k l",
            b">From a@b Fri Jul 8 12:08 2011",
            b"from a@b Fri Jul 8 12:08 2011",
        ] {
            assert!(!envelope(line), "{line:?}");
        }
    }
}
