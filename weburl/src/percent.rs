//! Percent-encoding (URL Standard 1.3): the encode sets, UTF-8
//! percent-encoding of a code point, and percent-decoding of bytes.

use alloc::string::String;
use alloc::vec::Vec;

/// A percent-encode set: which ASCII bytes are encoded. Every byte above
/// U+007E (so every byte of a non-ASCII code point) is in every set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Set {
    /// C0 controls and above U+007E.
    C0Control,
    /// C0, space, `"`, `<`, `>`, `` ` ``.
    Fragment,
    /// C0, space, `"`, `#`, `<`, `>`.
    Query,
    /// The query set and `'`.
    SpecialQuery,
    /// The query set and `?`, `^`, `` ` ``, `{`, `}`.
    Path,
    /// The path set and `/`, `:`, `;`, `=`, `@`, `[` to `^`, `|`.
    Userinfo,
    /// The userinfo set and `$` to `&`, `+`, `,`.
    Component,
}

impl Set {
    /// Whether byte `b` is encoded under this set.
    pub fn contains(self, b: u8) -> bool {
        if !(0x20..=0x7E).contains(&b) {
            return true;
        }
        match self {
            Set::C0Control => false,
            Set::Fragment => matches!(b, b' ' | b'"' | b'<' | b'>' | b'`'),
            Set::Query => matches!(b, b' ' | b'"' | b'#' | b'<' | b'>'),
            Set::SpecialQuery => Set::Query.contains(b) || b == b'\'',
            Set::Path => Set::Query.contains(b) || matches!(b, b'?' | b'^' | b'`' | b'{' | b'}'),
            Set::Userinfo => {
                Set::Path.contains(b)
                    || matches!(
                        b,
                        b'/' | b':' | b';' | b'=' | b'@' | b'[' | b'\\' | b']' | b'|'
                    )
            }
            Set::Component => {
                Set::Userinfo.contains(b) || matches!(b, b'$' | b'%' | b'&' | b'+' | b',')
            }
        }
    }
}

const HEX: &[u8; 16] = b"0123456789ABCDEF";

/// Appends `c`, UTF-8 percent-encoded under `set`, to `out`.
pub fn encode_char(c: char, set: Set, out: &mut String) {
    let mut buf = [0u8; 4];
    for &b in c.encode_utf8(&mut buf).as_bytes() {
        encode_byte(b, set, out);
    }
}

/// Appends every code point of `s`, UTF-8 percent-encoded under `set`.
pub fn encode_str(s: &str, set: Set, out: &mut String) {
    for &b in s.as_bytes() {
        encode_byte(b, set, out);
    }
}

fn encode_byte(b: u8, set: Set, out: &mut String) {
    if set.contains(b) {
        out.push('%');
        out.push(char::from(HEX[usize::from(b >> 4)]));
        out.push(char::from(HEX[usize::from(b & 15)]));
    } else {
        out.push(char::from(b));
    }
}

fn hex_value(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Percent-decodes `input`: each `%` followed by two hex digits is that byte;
/// any other `%` is kept as it is.
pub fn decode(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        let b = input[i];
        if b == b'%'
            && i + 2 < input.len()
            && let (Some(h), Some(l)) = (hex_value(input[i + 1]), hex_value(input[i + 2]))
        {
            out.push(h << 4 | l);
            i += 3;
            continue;
        }
        out.push(b);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_keeps_a_bad_or_short_escape() {
        assert_eq!(decode(b"%41%4"), b"A%4");
        assert_eq!(decode(b"%zz%"), b"%zz%");
        assert_eq!(decode(b"%e2%82%ac"), "€".as_bytes());
    }

    #[test]
    fn the_sets_nest() {
        for b in 0..=255u8 {
            let order = [
                Set::C0Control,
                Set::Query,
                Set::Path,
                Set::Userinfo,
                Set::Component,
            ];
            for w in order.windows(2) {
                assert!(!w[0].contains(b) || w[1].contains(b), "{b:#x}");
            }
            assert!(!Set::Query.contains(b) || Set::SpecialQuery.contains(b));
            assert!(!Set::C0Control.contains(b) || Set::Fragment.contains(b));
        }
        let mut s = String::new();
        encode_str("a b^\u{e9}", Set::Path, &mut s);
        assert_eq!(s, "a%20b%5E%C3%A9");
    }
}
