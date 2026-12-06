//! WebVTT timestamps, as the spec's "collect a WebVTT timestamp" has them:
//! `[hh:]mm:ss.ttt`, hours of any length when not two digits (or over 59).

/// Digits at the start of `s`: how many.
fn digit_len(s: &str) -> usize {
    s.bytes().take_while(u8::is_ascii_digit).count()
}

/// The value of ASCII digits, leading zeros free; `None` past nine digits.
fn value(d: &str) -> Option<u64> {
    let d = d.trim_start_matches('0');
    if d.len() > 9 {
        return None;
    }
    Some(if d.is_empty() { 0 } else { d.parse().ok()? })
}

/// A timestamp at the start of `s`: milliseconds, and the bytes it took.
pub(crate) fn timestamp(s: &str) -> Option<(u64, usize)> {
    let n1 = digit_len(s);
    if n1 == 0 {
        return None;
    }
    // Not two digits, or past 59: this part is hours.
    let hours_first = n1 != 2 || value(&s[..n1]).is_none_or(|v| v > 59);
    let rest = s[n1..].strip_prefix(':')?;
    let n2 = digit_len(rest);
    if n2 != 2 {
        return None;
    }
    let second = value(&rest[..n2])?;
    let mut used = n1 + 1 + n2;
    let tail = &rest[n2..];
    let (hours, minutes, seconds) = if hours_first || tail.starts_with(':') {
        let tail = tail.strip_prefix(':')?;
        let n3 = digit_len(tail);
        if n3 != 2 {
            return None;
        }
        used += 1 + n3;
        (value(&s[..n1])?, second, value(&tail[..n3])?)
    } else {
        (0, value(&s[..n1])?, second)
    };
    let frac = s[used..].strip_prefix('.')?;
    if digit_len(frac) != 3 {
        return None;
    }
    used += 4;
    if minutes > 59 || seconds > 59 {
        return None;
    }
    let millis = value(&frac[..3])?;
    Some((
        ((hours * 60 + minutes) * 60 + seconds) * 1000 + millis,
        used,
    ))
}

/// `start --> end` and then the settings text, as the spec reads a timing
/// line: white space is skipped, not required, around the arrow.
pub(crate) fn timing(line: &str) -> Option<(u64, u64, &str)> {
    let blank = |c: char| matches!(c, ' ' | '\t' | '\u{c}');
    let s = line.trim_start_matches(blank);
    let (start, n) = timestamp(s)?;
    let s = s[n..].trim_start_matches(blank).strip_prefix("-->")?;
    let s = s.trim_start_matches(blank);
    let (end, n) = timestamp(s)?;
    Some((start, end, &s[n..]))
}
