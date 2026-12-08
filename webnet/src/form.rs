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
//! - [`submit_text_plain`] is `enctype="text/plain"`: `name=value` and CR LF.
//! - [`check_charset`] and [`accept_charset`]: the form's encoding is UTF-8 and
//!   nothing else; any other label is [`Error::Charset`]. `accept-charset` is
//!   read more strictly than HTML does (only a first label that is UTF-8 passes).
//!
//! A file entry's value is its file name in every encoding but multipart: the
//! urlencoded and `text/plain` functions take `(name, value)` strings, and a
//! caller with a file input passes the file name as the value (HTML's rule).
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
/// empty list is the default, UTF-8; otherwise the **first** label must be a
/// UTF-8 one, and anything else is [`Error::Charset`]. HTML's "selecting a form
/// submission encoding" takes the first label it knows (so `iso-8859-1 utf-8`
/// is windows-1252 there, and here it is refused), skips labels it does not
/// know (here they are refused, since an unknown first label is not UTF-8), and
/// submits UTF-16 labels as UTF-8 (here refused). It differs from HTML on those
/// two, by being stricter: an encoding other than UTF-8 is refused by name
/// rather than guessed at. The full label table is out of scope for this crate.
pub fn accept_charset(list: &str) -> Result<(), Error> {
    let mut tokens = list
        .split([' ', '\t', '\n', '\x0c', '\r'])
        .filter(|t| !t.is_empty());
    match tokens.next() {
        None => Ok(()),
        Some(first) => check_charset(first),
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

/// Appends `s` encoded; `false` once `out` would pass `max`. With `newlines`,
/// each lone CR or LF, and each CR LF, is written `%0D%0A` (HTML's newline
/// normalization, folded in so that no copy is made). A byte is counted before
/// it is written, so `out` never passes `max`.
fn push_encoded(out: &mut String, s: &str, max: usize, newlines: bool) -> bool {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        i += 1;
        let (need, nl) = match b {
            b'\r' | b'\n' if newlines => (6, true),
            b' ' | b'*' | b'-' | b'.' | b'_' | b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' => {
                (1, false)
            }
            _ => (3, false),
        };
        if out.len().saturating_add(need) > max {
            return false;
        }
        if nl {
            if b == b'\r' && bytes.get(i) == Some(&b'\n') {
                i += 1;
            }
            out.push_str("%0D%0A");
            continue;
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

fn encode_pairs(pairs: &[(&str, &str)], l: &Limits, newlines: bool) -> Result<String, Error> {
    if pairs.len() > l.max_fields {
        return Err(Error::TooManyFields);
    }
    let mut out = String::new();
    for (i, (n, v)) in pairs.iter().enumerate() {
        // The output is never shorter than the input: refuse before building.
        if out.len().saturating_add(n.len()).saturating_add(v.len()) > l.max_bytes {
            return Err(Error::TooLarge);
        }
        if i > 0 {
            out.push('&');
        }
        if !push_encoded(&mut out, n, l.max_bytes, newlines) {
            return Err(Error::TooLarge);
        }
        out.push('=');
        if !push_encoded(&mut out, v, l.max_bytes, newlines) || out.len() > l.max_bytes {
            return Err(Error::TooLarge);
        }
    }
    Ok(out)
}

/// The URL Standard's `application/x-www-form-urlencoded` serializer: `name=value`
/// pairs joined by `&`, a space as `+`, and every byte but ASCII letters,
/// digits and `*-._` as `%XX` of its UTF-8 form. The output is never held past
/// [`Limits::max_bytes`].
pub fn serialize(pairs: &[(&str, &str)], l: &Limits) -> Result<String, Error> {
    encode_pairs(pairs, l, false)
}

/// The form submission's urlencoded body (or GET query): [`serialize`] with
/// each lone CR or LF in a name or value made CR LF first. For a file input the
/// value is the file name (HTML's rule), which the caller passes. The newlines are
/// written as they are encoded, so nothing is copied or normalized ahead of
/// the cap.
pub fn submit_urlencoded(pairs: &[(&str, &str)], l: &Limits) -> Result<String, Error> {
    encode_pairs(pairs, l, true)
}

/// The form submission's `text/plain` body (HTML section 4.10.21.9, for
/// `enctype="text/plain"`, which is not for machines to read back): each pair
/// is `name=value` and CR LF, lone CR and LF in a name or value made CR LF, and
/// nothing is escaped. For a file input the value is the file name (HTML's
/// rule), which the caller passes. Limits as [`serialize`].
pub fn submit_text_plain(pairs: &[(&str, &str)], l: &Limits) -> Result<String, Error> {
    if pairs.len() > l.max_fields {
        return Err(Error::TooManyFields);
    }
    let mut out = String::new();
    for (n, v) in pairs {
        if out.len().saturating_add(n.len()).saturating_add(v.len()) > l.max_bytes {
            return Err(Error::TooLarge);
        }
        for (i, part) in [n, v].into_iter().enumerate() {
            if i == 1 {
                out.push('=');
            }
            let mut it = part.chars().peekable();
            while let Some(c) = it.next() {
                let more = match c {
                    '\r' | '\n' => 2,
                    c => c.len_utf8(),
                };
                if out.len().saturating_add(more) > l.max_bytes {
                    return Err(Error::TooLarge);
                }
                match c {
                    '\r' | '\n' => {
                        if c == '\r' && it.peek() == Some(&'\n') {
                            it.next();
                        }
                        out.push_str("\r\n");
                    }
                    c => out.push(c),
                }
            }
        }
        if out.len().saturating_add(2) > l.max_bytes {
            return Err(Error::TooLarge);
        }
        out.push_str("\r\n");
    }
    Ok(out)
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
        // A boundary may hold bytes that are not token characters (a space,
        // `(),/:=?`); the header then needs it in quotes.
        let token = self
            .boundary
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&c));
        if token {
            s.push_str(&self.boundary);
        } else {
            s.push('"');
            s.push_str(&self.boundary);
            s.push('"');
        }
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

/// Writes `bytes` to `body` within `max`, after looking for the boundary in
/// them when `finder` is given (those are the caller's bytes: a boundary has no
/// `"`, `;`, CR or LF, so none can span from them into the fixed text).
fn put(
    body: &mut Vec<u8>,
    bytes: &[u8],
    max: usize,
    finder: Option<&mut Finder<'_>>,
) -> Result<(), Error> {
    if body.len().saturating_add(bytes.len()) > max {
        return Err(Error::TooLarge);
    }
    if finder.is_some_and(|f| f.feed(bytes)) {
        return Err(Error::BoundaryInBody);
    }
    body.extend_from_slice(bytes);
    Ok(())
}

/// Writes `s` as HTML escapes a name or file name in `Content-Disposition`
/// (`"` is `%22`, CR `%0D`, LF `%0A`; with `newlines`, a lone CR or LF, and CR
/// LF, are first CR LF, so `%0D%0A`), piece by piece, each counted before it is
/// written.
fn put_escaped(
    body: &mut Vec<u8>,
    s: &str,
    newlines: bool,
    max: usize,
    f: &mut Finder<'_>,
) -> Result<(), Error> {
    let b = s.as_bytes();
    let (mut run, mut i) = (0, 0);
    while i < b.len() {
        let rep: &[u8] = match (b[i], newlines) {
            (b'"', _) => b"%22",
            (b'\r', true) => b"%0D%0A",
            (b'\n', true) => b"%0D%0A",
            (b'\r', false) => b"%0D",
            (b'\n', false) => b"%0A",
            _ => {
                i += 1;
                continue;
            }
        };
        put(body, &b[run..i], max, Some(f))?;
        put(body, rep, max, Some(f))?;
        if newlines && b[i] == b'\r' && b.get(i + 1) == Some(&b'\n') {
            i += 1;
        }
        i += 1;
        run = i;
    }
    put(body, &b[run..], max, Some(f))
}

/// Writes a text value: lone CR and LF made CR LF, piece by piece.
fn put_text(body: &mut Vec<u8>, s: &str, max: usize, f: &mut Finder<'_>) -> Result<(), Error> {
    let b = s.as_bytes();
    let (mut run, mut i) = (0, 0);
    while i < b.len() {
        if !matches!(b[i], b'\r' | b'\n') {
            i += 1;
            continue;
        }
        put(body, &b[run..i], max, Some(f))?;
        put(body, b"\r\n", max, Some(f))?;
        if b[i] == b'\r' && b.get(i + 1) == Some(&b'\n') {
            i += 1;
        }
        i += 1;
        run = i;
    }
    put(body, &b[run..], max, Some(f))
}

/// Encodes `entries` as `multipart/form-data` with `boundary`: the name and
/// every string value have lone CR and LF made CR LF, names and file names are
/// escaped, and each part follows `--boundary` and a CR LF. The delimiter must not
/// occur in any byte the caller supplied ([`Error::BoundaryInBody`]; the
/// encoder's own header text is not searched; neither is the stream type that
/// replaces an invalid one). The types of all the file entries together may not
/// be longer than [`Limits::max_bytes`], even when they are replaced, as the look
/// at each is charged to it. Every piece is counted against
/// [`Limits::max_bytes`] before it is written, so the body is never held past
/// the cap whatever the entries are, aliased or not.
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
    let max = l.max_bytes;
    let mut finder = Finder::new(boundary.as_bytes());
    let mut body: Vec<u8> = Vec::new();
    let mut scanned = 0usize;
    let delimiter = |body: &mut Vec<u8>| -> Result<(), Error> {
        put(body, b"--", max, None)?;
        put(body, boundary.as_bytes(), max, None)
    };
    for e in entries {
        delimiter(&mut body)?;
        put(
            &mut body,
            b"\r\nContent-Disposition: form-data; name=\"",
            max,
            None,
        )?;
        finder.restart();
        put_escaped(&mut body, e.name, true, max, &mut finder)?;
        put(&mut body, b"\"", max, None)?;
        match e.value {
            Value::Text(t) => {
                put(&mut body, b"\r\n\r\n", max, None)?;
                finder.restart();
                put_text(&mut body, t, max, &mut finder)?;
            }
            Value::File {
                filename,
                content_type,
                data,
            } => {
                put(&mut body, b"; filename=\"", max, None)?;
                finder.restart();
                put_escaped(&mut body, filename, false, max, &mut finder)?;
                put(&mut body, b"\"\r\nContent-Type: ", max, None)?;
                // The type is looked at once, and the look is charged to the cap
                // (all the types together may not be longer than it), so a
                // long type that is replaced costs what it says.
                scanned = scanned.saturating_add(content_type.len());
                if scanned > max {
                    return Err(Error::TooLarge);
                }
                let ok = !content_type.is_empty()
                    && content_type.bytes().all(|b| (0x20..=0x7e).contains(&b));
                finder.restart();
                if ok {
                    put(&mut body, content_type.as_bytes(), max, Some(&mut finder))?;
                } else {
                    // Ours, not the caller's: not searched for the boundary.
                    put(&mut body, b"application/octet-stream", max, None)?;
                }
                put(&mut body, b"\r\n\r\n", max, None)?;
                finder.restart();
                put(&mut body, data, max, Some(&mut finder))?;
            }
        }
        put(&mut body, b"\r\n", max, None)?;
    }
    delimiter(&mut body)?;
    put(&mut body, b"--\r\n", max, None)?;
    Ok(Multipart {
        boundary: boundary.into(),
        body,
    })
}
