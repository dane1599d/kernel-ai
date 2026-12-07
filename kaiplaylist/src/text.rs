//! Lines and encodings.

use crate::{Ceiling, Encoding, Error, Limits};
use alloc::borrow::Cow;
use alloc::string::String;

/// The lines of a file: split at `\n`, `\r\n` or a lone `\r`, counted and
/// measured as they come, with no allocation.
pub struct Lines<'a> {
    rest: &'a [u8],
    n: usize,
    max_lines: usize,
    max_line: usize,
}

impl<'a> Lines<'a> {
    pub fn new(bytes: &'a [u8], l: &Limits) -> Self {
        Lines {
            rest: bytes,
            n: 0,
            max_lines: l.max_lines,
            max_line: l.max_line,
        }
    }

    /// The next line and its number, or none at the end.
    pub fn next_line(&mut self) -> Result<Option<(usize, &'a [u8])>, Error> {
        if self.rest.is_empty() {
            return Ok(None);
        }
        let end = self
            .rest
            .iter()
            .position(|&b| b == b'\n' || b == b'\r')
            .unwrap_or(self.rest.len());
        let line = &self.rest[..end];
        let mut skip = end;
        if skip < self.rest.len() {
            skip += 1;
            if self.rest[end] == b'\r' && self.rest.get(skip) == Some(&b'\n') {
                skip += 1;
            }
        }
        self.rest = &self.rest[skip..];
        self.n += 1;
        if self.n > self.max_lines {
            return Err(Error::TooBig(Ceiling::Lines));
        }
        if line.len() > self.max_line {
            return Err(Error::TooBig(Ceiling::Line));
        }
        Ok(Some((self.n, line)))
    }
}

pub fn trim(mut b: &[u8]) -> &[u8] {
    while let [f, r @ ..] = b {
        if *f == b' ' || *f == b'\t' {
            b = r
        } else {
            break;
        }
    }
    while let [r @ .., l] = b {
        if *l == b' ' || *l == b'\t' {
            b = r
        } else {
            break;
        }
    }
    b
}

/// A line as text. UTF-8 that is not is `BadUtf8`; Latin-1 cannot fail.
pub fn decode(line: &[u8], enc: Encoding, n: usize) -> Result<Cow<'_, str>, Error> {
    match enc {
        Encoding::Utf8 => core::str::from_utf8(line)
            .map(Cow::Borrowed)
            .map_err(|_| Error::BadUtf8(n)),
        Encoding::Latin1 => {
            if line.is_ascii() {
                // Checked just now, so this cannot fail.
                core::str::from_utf8(line)
                    .map(Cow::Borrowed)
                    .map_err(|_| Error::BadUtf8(n))
            } else {
                Ok(Cow::Owned(
                    line.iter().map(|&b| b as char).collect::<String>(),
                ))
            }
        }
    }
}

/// A byte order mark means UTF-8.
pub fn strip_bom(bytes: &[u8], enc: Encoding) -> (&[u8], Encoding) {
    match bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        Some(r) => (r, Encoding::Utf8),
        None => (bytes, enc),
    }
}

/// A title worth keeping: not empty, no control character, not past `max`.
pub fn clean_title(s: &str, max: usize) -> Option<&str> {
    let s = s.trim();
    if s.is_empty() || s.len() > max || s.chars().any(char::is_control) {
        None
    } else {
        Some(s)
    }
}

pub fn starts_with_ci(s: &str, prefix: &str) -> bool {
    s.get(..prefix.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
}

/// Seconds as milliseconds: `123`, `123.4`; `-1` and the unreadable are none.
pub fn seconds_ms(s: &str) -> Option<u64> {
    let (whole, frac) = match s.split_once('.') {
        Some((w, f)) => (w, f),
        None => (s, ""),
    };
    if whole.is_empty() || whole.len() > 9 || !whole.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut ms = whole.parse::<u64>().ok()? * 1000;
    let mut scale = 100;
    for b in frac.bytes().take(3) {
        ms += (b - b'0') as u64 * scale;
        scale /= 10;
    }
    Some(ms)
}
