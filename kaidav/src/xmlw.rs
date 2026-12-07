//! Writing the XML of a request: text and attribute values are escaped, and
//! one with a character XML does not allow is refused first.

use crate::Error;
use alloc::string::String;

/// `s` as text or an attribute value: `&`, `<`, `>` and `"` replaced.
pub(crate) fn esc(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
}

/// `s` has no control character and no U+FFFE or U+FFFF, and is no longer
/// than `max`.
pub(crate) fn plain(s: &str, what: &'static str, max: usize) -> Result<(), Error> {
    if s.len() > max {
        return Err(Error::TooLong { what, max });
    }
    match s
        .chars()
        .any(|c| c < ' ' || c == '\u{7F}' || matches!(c, '\u{FFFE}' | '\u{FFFF}'))
    {
        true => Err(Error::BadValue(what)),
        false => Ok(()),
    }
}

pub(crate) const PROLOG: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n";
