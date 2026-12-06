//! WebVTT timestamps: `[hh:]mm:ss.ttt`.

/// Digits at the start of `s`: their value and count, up to nine of them.
fn digits(s: &str) -> Option<(u64, usize)> {
    let n = s.bytes().take_while(u8::is_ascii_digit).count();
    if n == 0 || n > 9 {
        return None;
    }
    Some((s[..n].parse().ok()?, n))
}

/// A timestamp at the start of `s`: milliseconds, and the bytes it took.
/// Minutes and seconds are two digits and at most 59, milliseconds three, and
/// hours two or more.
pub(crate) fn timestamp(s: &str) -> Option<(u64, usize)> {
    let (first, n1) = digits(s)?;
    let rest = s[n1..].strip_prefix(':')?;
    let (second, n2) = digits(rest)?;
    if n2 != 2 || second > 59 {
        return None;
    }
    let mut used = n1 + 1 + n2;
    let (hours, minutes, seconds) = match rest[n2..].strip_prefix(':') {
        Some(tail) => {
            let (third, n3) = digits(tail)?;
            if n3 != 2 || third > 59 || n1 < 2 {
                return None;
            }
            used += 1 + n3;
            (first, second, third)
        }
        None => {
            if n1 != 2 || first > 59 {
                return None;
            }
            (0, first, second)
        }
    };
    let frac = s[used..].strip_prefix('.')?;
    let (millis, n4) = digits(frac)?;
    if n4 != 3 {
        return None;
    }
    used += 1 + n4;
    Some((
        ((hours * 60 + minutes) * 60 + seconds) * 1000 + millis,
        used,
    ))
}

/// `start --> end` and then settings, if both stamps are good and the end is
/// after the start. The settings text is what follows the end stamp.
pub(crate) fn timing(line: &str) -> Option<(u64, u64, &str)> {
    let blank = |c: char| matches!(c, ' ' | '\t');
    let (start, n) = timestamp(line)?;
    let rest = &line[n..];
    let after = rest.trim_start_matches(blank);
    if after.len() == rest.len() {
        return None;
    }
    let after = after.strip_prefix("-->")?;
    let ws = after.trim_start_matches(blank);
    if ws.len() == after.len() {
        return None;
    }
    let (end, n) = timestamp(ws)?;
    (end > start).then_some((start, end, &ws[n..]))
}
