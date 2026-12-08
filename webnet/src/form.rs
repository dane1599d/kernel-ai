//! HTML form encoding without JavaScript (HTML Standard section 4.10.21,
//! "Form submission", and the URL Standard's `application/x-www-form-urlencoded`).
//!
//! - [`serialize`] and [`parse`] are the URL Standard's serializer and parser
//!   (what `URLSearchParams` does): the pairs of a GET query or a POST body.
//!   [`submit_urlencoded`] is the form submission's use of the serializer, which
//!   first turns every lone CR or LF in a name or value into CR LF.
//! - [`multipart`] is the `multipart/form-data` encoder: the boundary comes from
//!   a nonce the caller gives, a boundary that occurs in any part is an error
//!   (the caller tries another nonce), names and file names are escaped as the
//!   HTML Standard says (`"` is `%22`, CR is `%0D`, LF is `%0A`), and a file's
//!   type that has a byte outside U+0020 to U+007E is read as none.
//! - [`check_charset`] and [`accept_charset`]: the form's encoding is UTF-8 and
//!   nothing else; any other label is [`Error::Charset`].
//!
//! Lone surrogates. HTML turns every string of an entry into a scalar value
//! string before it is encoded: a lone surrogate becomes U+FFFD. A Rust `&str`
//! cannot hold one, so none reaches this API from `&str`. They come from UTF-16
//! text, which is what JavaScript and the DOM hold (WTF-16 in the sense that it
//! may be ill-formed): the layer that reads a control's value out of the DOM
//! calls [`from_utf16`], which does that replacement, before it builds entries.
//! Text that reaches this crate as bytes is read as UTF-8 and any ill-formed
//! sequence is U+FFFD too ([`parse`] does that).
//!
//! Limits, on every entry point: at most [`Limits::max_fields`] pairs or
//! entries, and at most [`Limits::max_bytes`] of input (parsing) or output
//! (serializing). A string is read and written once, so the work is linear in
//! the size of the result; nothing here panics on any input.

use crate::dataurl::percent_decode;
use alloc::string::String;
use alloc::vec::Vec;

/// The caps on one encoding or parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The most pairs (urlencoded) or entries (multipart).
    pub max_fields: usize,
    /// The most octets of input to [`parse`], or of output of an encoder.
    pub max_bytes: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_fields: 4096,
            max_bytes: 8 << 20,
        }
    }
}

/// Why a form was not encoded or read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// More than [`Limits::max_fields`].
    TooManyFields,
    /// More than [`Limits::max_bytes`].
    TooLarge,
    /// An encoding other than UTF-8.
    Charset,
    /// A boundary that is empty, over 70 characters, ends in a space or has a
    /// character RFC 2046 does not allow.
    BadBoundary,
    /// The boundary occurs in a name, a file name, a type or a value: choose
    /// another.
    BoundaryInBody,
}

/// The `_charset_` value for a form of this crate: its one encoding.
pub const CHARSET: &str = "UTF-8";

/// The labels the Encoding Standard gives UTF-8.
const UTF8_LABELS: [&str; 6] = [
    "unicode-1-1-utf-8",
    "unicode11utf8",
    "unicode20utf8",
    "utf-8",
    "utf8",
    "x-unicode20utf8",
];

/// Whether `label` (ASCII white space around it ignored, case ignored) names
/// UTF-8. Any other is [`Error::Charset`], by name: not a guess, not a
/// conversion.
pub fn check_charset(label: &str) -> Result<(), Error> {
    let l = label.trim_matches(|c| matches!(c, ' ' | '\t' | '\n' | '\x0c' | '\r'));
    if UTF8_LABELS.iter().any(|u| l.eq_ignore_ascii_case(u)) {
        Ok(())
    } else {
        Err(Error::Charset)
    }
}

/// The `accept-charset` attribute: labels separated by ASCII white space. An
/// empty list is the default, UTF-8; otherwise one of them must be UTF-8 (the
/// HTML Standard takes the first it supports), and a list of others is refused.
pub fn accept_charset(list: &str) -> Result<(), Error> {
    let mut tokens = list
        .split([' ', '\t', '\n', '\x0c', '\r'])
        .filter(|t| !t.is_empty())
        .peekable();
    if tokens.peek().is_none() {
        return Ok(());
    }
    if tokens.any(|t| check_charset(t).is_ok()) {
        Ok(())
    } else {
        Err(Error::Charset)
    }
}

/// A string from UTF-16 code units, each lone surrogate replaced with U+FFFD:
/// HTML's "convert to a scalar value string".
pub fn from_utf16(units: &[u16]) -> String {
    char::decode_utf16(units.iter().copied())
        .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// Every lone CR or LF as CR LF (HTML's newline normalization).
pub fn normalize_newlines(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\r' => {
                out.push_str("\r\n");
                if it.peek() == Some(&'\n') {
                    it.next();
                }
            }
            '\n' => out.push_str("\r\n"),
            c => out.push(c),
        }
    }
    out
}

/// Appends `s` encoded; `false` once `out` would pass `max`.
fn push_encoded(out: &mut String, s: &str, max: usize) -> bool {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for &b in s.as_bytes() {
        if out.len() + 3 > max {
            // A byte may need three: the exact count decides.
            let need = match b {
                b' ' | b'*' | b'-' | b'.' | b'_' | b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' => 1,
                _ => 3,
            };
            if out.len() + need > max {
                return false;
            }
        }
        match b {
            b' ' => out.push('+'),
            b'*' | b'-' | b'.' | b'_' | b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' => {
                out.push(char::from(b));
            }
            _ => {
                out.push('%');
                out.push(char::from(HEX[usize::from(b >> 4)]));
                out.push(char::from(HEX[usize::from(b & 15)]));
            }
        }
    }
    true
}

/// The URL Standard's `application/x-www-form-urlencoded` serializer: `name=value`
/// pairs joined by `&`, a space as `+`, and every byte but ASCII letters,
/// digits and `*-._` as `%XX` of its UTF-8 form.
pub fn serialize(pairs: &[(&str, &str)], l: &Limits) -> Result<String, Error> {
    if pairs.len() > l.max_fields {
        return Err(Error::TooManyFields);
    }
    let mut out = String::new();
    for (i, (n, v)) in pairs.iter().enumerate() {
        // The output is never shorter than the input: refuse before building.
        if out.len().saturating_add(n.len()).saturating_add(v.len())
            >= l.max_bytes.saturating_add(1)
        {
            return Err(Error::TooLarge);
        }
        if i > 0 {
            out.push('&');
        }
        if !push_encoded(&mut out, n, l.max_bytes) {
            return Err(Error::TooLarge);
        }
        out.push('=');
        if !push_encoded(&mut out, v, l.max_bytes) || out.len() > l.max_bytes {
            return Err(Error::TooLarge);
        }
    }
    Ok(out)
}

/// The form submission's urlencoded body (or GET query): the pairs with each
/// lone CR or LF made CR LF, then [`serialize`]d.
pub fn submit_urlencoded(pairs: &[(&str, &str)], l: &Limits) -> Result<String, Error> {
    let owned: Vec<(String, String)> = pairs
        .iter()
        .take(l.max_fields.saturating_add(1))
        .map(|(n, v)| (normalize_newlines(n), normalize_newlines(v)))
        .collect();
    let refs: Vec<(&str, &str)> = owned.iter().map(|(n, v)| (&**n, &**v)).collect();
    serialize(&refs, l)
}

/// The URL Standard's parser: split at `&`, skip empty sequences, split each
/// at its first `=` (none: the value is empty), `+` is a space, percent-decode,
/// read as UTF-8 with U+FFFD for what is not (a leading BOM stays).
pub fn parse(input: &[u8], l: &Limits) -> Result<Vec<(String, String)>, Error> {
    if input.len() > l.max_bytes {
        return Err(Error::TooLarge);
    }
    let mut out = Vec::new();
    for seq in input.split(|&b| b == b'&').filter(|s| !s.is_empty()) {
        if out.len() >= l.max_fields {
            return Err(Error::TooManyFields);
        }
        let (n, v) = match seq.iter().position(|&b| b == b'=') {
            Some(i) => (&seq[..i], &seq[i + 1..]),
            None => (seq, &seq[seq.len()..]),
        };
        out.push((decode(n), decode(v)));
    }
    Ok(out)
}

fn decode(b: &[u8]) -> String {
    let plus: Vec<u8> = b
        .iter()
        .map(|&c| if c == b'+' { b' ' } else { c })
        .collect();
    String::from_utf8_lossy(&percent_decode(&plus)).into_owned()
}

/// A value of an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Value<'a> {
    Text(&'a str),
    File {
        filename: &'a str,
        /// The file's type; empty, or one with a byte outside U+0020 to U+007E,
        /// is `application/octet-stream`.
        content_type: &'a str,
        data: &'a [u8],
    },
}

/// One entry of a form's entry list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry<'a> {
    pub name: &'a str,
    pub value: Value<'a>,
}

/// An encoded `multipart/form-data` body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Multipart {
    pub boundary: String,
    pub body: Vec<u8>,
}

impl Multipart {
    /// The `Content-Type` header value for the request.
    pub fn content_type(&self) -> String {
        let mut s = String::from("multipart/form-data; boundary=");
        s.push_str(&self.boundary);
        s
    }
}

/// A boundary made from `nonce` (16 octets from the caller's random source):
/// 19 characters and 32 hex digits, 51 in all.
pub fn boundary_from_nonce(nonce: &[u8; 16]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::from("----KaiFormBoundary");
    for &b in nonce {
        s.push(char::from(HEX[usize::from(b >> 4)]));
        s.push(char::from(HEX[usize::from(b & 15)]));
    }
    s
}

fn boundary_ok(b: &str) -> bool {
    !b.is_empty()
        && b.len() <= 70
        && !b.ends_with(' ')
        && b.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"'()+_,-./:=? ".contains(&c))
}

/// HTML's escape of a name or file name in `Content-Disposition`.
fn escape(s: &str, out: &mut Vec<u8>) {
    for &b in s.as_bytes() {
        match b {
            b'\n' => out.extend_from_slice(b"%0A"),
            b'\r' => out.extend_from_slice(b"%0D"),
            b'"' => out.extend_from_slice(b"%22"),
            b => out.push(b),
        }
    }
}

/// Finds a fixed pattern in a stream of pieces, one pass in all (KMP).
struct Finder<'a> {
    pat: &'a [u8],
    fail: Vec<usize>,
    at: usize,
}

impl<'a> Finder<'a> {
    fn new(pat: &'a [u8]) -> Finder<'a> {
        let mut fail = alloc::vec![0; pat.len()];
        let mut k = 0;
        for i in 1..pat.len() {
            while k > 0 && pat[i] != pat[k] {
                k = fail[k - 1];
            }
            if pat[i] == pat[k] {
                k += 1;
            }
            fail[i] = k;
        }
        Finder { pat, fail, at: 0 }
    }

    /// Whether the pattern ends inside `data`, which follows what came before.
    /// A part is separate from the next: call [`Finder::restart`] between.
    fn feed(&mut self, data: &[u8]) -> bool {
        for &c in data {
            while self.at > 0 && (self.at == self.pat.len() || c != self.pat[self.at]) {
                self.at = self.fail[self.at - 1];
            }
            if c == self.pat[self.at] {
                self.at += 1;
                if self.at == self.pat.len() {
                    return true;
                }
            }
        }
        false
    }

    fn restart(&mut self) {
        self.at = 0;
    }
}

/// Encodes `entries` as `multipart/form-data` with a boundary from `nonce`.
pub fn multipart(entries: &[Entry<'_>], nonce: &[u8; 16], l: &Limits) -> Result<Multipart, Error> {
    multipart_with_boundary(entries, &boundary_from_nonce(nonce), l)
}

/// Encodes `entries` as `multipart/form-data` with `boundary`: the name and
/// every string value have lone CR and LF made CR LF, names and file names are
/// escaped, and each part follows `--boundary` and a CR LF. The delimiter must not
/// occur in any part ([`Error::BoundaryInBody`]).
pub fn multipart_with_boundary(
    entries: &[Entry<'_>],
    boundary: &str,
    l: &Limits,
) -> Result<Multipart, Error> {
    if !boundary_ok(boundary) {
        return Err(Error::BadBoundary);
    }
    if entries.len() > l.max_fields {
        return Err(Error::TooManyFields);
    }
    let mut finder = Finder::new(boundary.as_bytes());
    let mut body: Vec<u8> = Vec::new();
    let guard = |body: &Vec<u8>, extra: usize| {
        if body.len().saturating_add(extra) > l.max_bytes {
            Err(Error::TooLarge)
        } else {
            Ok(())
        }
    };
    for e in entries {
        // Refuse by the sizes the caller gave before building anything.
        let given = match e.value {
            Value::Text(t) => t.len(),
            Value::File {
                filename,
                content_type,
                data,
            } => filename.len() + content_type.len() + data.len(),
        };
        guard(&body, e.name.len().saturating_add(given))?;
        // A part is its header lines, a blank line and the value.
        let mut head: Vec<u8> = Vec::new();
        head.extend_from_slice(b"--");
        head.extend_from_slice(boundary.as_bytes());
        head.extend_from_slice(b"\r\nContent-Disposition: form-data; name=\"");
        escape(&normalize_newlines(e.name), &mut head);
        head.push(b'"');
        let text;
        let data: &[u8] = match e.value {
            Value::Text(t) => {
                text = normalize_newlines(t);
                text.as_bytes()
            }
            Value::File {
                filename,
                content_type,
                data,
            } => {
                head.extend_from_slice(b"; filename=\"");
                escape(filename, &mut head);
                head.extend_from_slice(b"\"\r\nContent-Type: ");
                let ok = !content_type.is_empty()
                    && content_type.bytes().all(|b| (0x20..=0x7e).contains(&b));
                head.extend_from_slice(if ok {
                    content_type.as_bytes()
                } else {
                    b"application/octet-stream"
                });
                data
            }
        };
        head.extend_from_slice(b"\r\n\r\n");
        guard(
            &body,
            head.len().saturating_add(data.len()).saturating_add(2),
        )?;
        // The boundary may not be in what the caller supplied: the header is
        // ours up to the delimiter at its start, so look after it.
        let skip = 2 + boundary.len();
        finder.restart();
        if finder.feed(&head[skip..]) {
            return Err(Error::BoundaryInBody);
        }
        finder.restart();
        if finder.feed(data) {
            return Err(Error::BoundaryInBody);
        }
        body.extend_from_slice(&head);
        body.extend_from_slice(data);
        body.extend_from_slice(b"\r\n");
    }
    guard(&body, 2 + boundary.len() + 4)?;
    body.extend_from_slice(b"--");
    body.extend_from_slice(boundary.as_bytes());
    body.extend_from_slice(b"--\r\n");
    Ok(Multipart {
        boundary: boundary.into(),
        body,
    })
}
