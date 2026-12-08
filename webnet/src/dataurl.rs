//! The Fetch standard's `data:` URL processor (section 3.2, "data: URL
//! processor"), with the forgiving-base64 decode of the Infra standard.
//!
//! [`process`] takes the URL as text and gives the MIME type and the body:
//! leading and trailing C0 controls and spaces are stripped, tabs and newlines
//! removed, the fragment dropped; the part before the first `,` is the type
//! (spaces trimmed, and only spaces: a form feed is a control, which the URL
//! parser writes `%0C`, so it stays in the type), the rest is percent-decoded,
//! and a type that ends in `;base64` (spaces allowed before `base64`, any case)
//! says the decoded body is base64 text, which is decoded again, and fails if
//! it is not valid. The type is read by kaisniff's `Mime::parse` (the WHATWG
//! MIME Sniffing parser). A type that is empty or does not parse is
//! `text/plain;charset=US-ASCII`; one that starts with `;` has `text/plain`
//! put before it (`;charset=x` is `text/plain;charset=x`).
//!
//! Limits and deviations, on purpose:
//! - A URL longer than [`MAX_DATA_URL`] bytes is [`Error::TooLong`], before any
//!   work; the body can never be longer than the URL. Browsers cap data URLs
//!   too, and this one is a number the caller can read.
//! - The type is read by kaisniff within its limits: only the first 4096 bytes
//!   (after `%XX` encoding), at most 64 parameters. A type whose essence does
//!   not fit is read as one that does not parse: the default type. A type
//!   longer than that is also the default type unless a `;` ends its subtype
//!   within the 4096 bytes, or the first byte past them that is not a space is
//!   a `;` or there is none (`text/html`, 5000 spaces and `x` is the default
//!   type, not `text/html`; with `;charset=x` instead of `x` it is `text/html`,
//!   the parameters being past what is read). The work on a type is bounded by those 4096 bytes
//!   and one scan of the spaces that follow them, which may be as long as the
//!   URL.
//! - A control or non-ASCII byte in the type is read as the URL parser writes it,
//!   `%XX` (`charset=é` is the value `%C3%A9`). The other encode sets are not
//!   applied: after a `?` in the type the query set would also encode a space,
//!   `"`, `<` and `>`, and here they stay as they are.
//! - A URL with `//` after `data:` has an authority, and the URL standard parses
//!   it as a host and port. Here it is read as `origin::parse_url` reads one,
//!   which differs from the standard both ways. Stricter: a host with a byte
//!   outside letters, digits and `-._~`, a port with leading zeros past five
//!   digits or past 65535, and an authority longer than `MAX_URL` (8192) bytes
//!   are [`Error::BadUrl`]. Laxer: a bracketed host is only checked for hex
//!   digits, `:` and `.`, so `data://[:]/,X` is accepted. Nothing else of the URL
//!   standard is applied.
//! - `data:/` and `data://` followed by a path are read as the text they are,
//!   not as a serialized URL: dot segments, an empty port or password are not
//!   normalized, so `data:/,a/../b` has the body `a/../b`.
//!
//! Every pass over the input is one pass: nothing here is more than linear in
//! the length of the URL, and no input makes a panic.

use crate::origin::{MAX_URL, parse_url};
use alloc::vec::Vec;
use kaisniff::{Limits, Mime};

/// Longest `data:` URL read, in bytes (16 MiB).
pub const MAX_DATA_URL: usize = 16 << 20;

/// Why a `data:` URL gave no resource.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Longer than [`MAX_DATA_URL`].
    TooLong,
    /// The scheme is not `data`.
    NotData,
    /// An authority that is not a valid host and port.
    BadUrl,
    /// No `,` ends the type.
    NoComma,
    /// `;base64` and a body that is not forgiving-base64.
    BadBase64,
}

/// A processed `data:` URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataUrl {
    pub mime: Mime,
    pub body: Vec<u8>,
}

/// The default type when none is given or it does not parse.
pub const DEFAULT_TYPE: &str = "text/plain;charset=US-ASCII";

/// Processes a `data:` URL.
pub fn process(url: &str) -> Result<DataUrl, Error> {
    if url.len() > MAX_DATA_URL {
        return Err(Error::TooLong);
    }
    let url = url.trim_matches(|c: char| c <= ' ');
    let mut input: Vec<u8> = url
        .bytes()
        .filter(|b| !matches!(b, b'\t' | b'\n' | b'\r'))
        .collect();
    if let Some(hash) = input.iter().position(|&b| b == b'#') {
        input.truncate(hash);
    }
    let rest = match input.split_at_checked(5) {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case(b"data:") => rest,
        _ => return Err(Error::NotData),
    };
    if let Some(after) = rest.strip_prefix(b"//") {
        let end = after
            .iter()
            .position(|b| matches!(b, b'/' | b'?'))
            .unwrap_or(after.len());
        if end > MAX_URL - 7 {
            return Err(Error::BadUrl);
        }
        // An empty host is allowed for a scheme that is not special (`data:///x`).
        let ok = end == 0 || {
            let mut probe = Vec::from(&b"data://"[..]);
            probe.extend_from_slice(&after[..end]);
            core::str::from_utf8(&probe)
                .ok()
                .and_then(parse_url)
                .is_some()
        };
        if !ok {
            return Err(Error::BadUrl);
        }
    }
    let comma = rest.iter().position(|&b| b == b',').ok_or(Error::NoComma)?;
    let mime_text = trim_spaces(&rest[..comma]);
    let mut body = percent_decode(&rest[comma + 1..]);
    let mut mime_text = mime_text;
    if let Some(head) = base64_flag(mime_text) {
        body = forgiving_base64(&body).ok_or(Error::BadBase64)?;
        mime_text = head;
    }
    let mime = parse_type(mime_text);
    Ok(DataUrl { mime, body })
}

/// The type without a trailing `;` + spaces + `base64`, when it has one.
fn base64_flag(t: &[u8]) -> Option<&[u8]> {
    let n = t.len().checked_sub(6)?;
    if !t[n..].eq_ignore_ascii_case(b"base64") {
        return None;
    }
    let mut head = &t[..n];
    while let [r @ .., b' '] = head {
        head = r;
    }
    let [head @ .., b';'] = head else { return None };
    Some(head)
}

/// What the URL parser does to the type before the processor sees it: a C0
/// control, DEL or a byte of a non-ASCII character is written `%XX`.
fn encode_c0(t: &[u8]) -> Vec<u8> {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = Vec::with_capacity(t.len());
    for &b in t {
        if !(0x20..=0x7e).contains(&b) {
            out.extend_from_slice(&[b'%', HEX[usize::from(b >> 4)], HEX[usize::from(b & 15)]]);
        } else {
            out.push(b);
        }
    }
    out
}

fn parse_type(t: &[u8]) -> Mime {
    let limits = Limits::default();
    let default =
        || Mime::parse(DEFAULT_TYPE.as_bytes(), &limits).expect("the default type is a valid type");
    // Only the first `max_mime` bytes are read, and encoding keeps prefixes, so
    // cutting before it gives the same type with work bounded by that and one
    // scan of the spaces after the cut. What is cut off still matters to
    // kaisniff, which looks at the first byte past its cut that is not white
    // space: a `;` there is kept as a `;` marker, any other byte as an `x`, and
    // nothing as no marker (`text/html`, 5000 spaces and `x` is not `text/html`,
    // and with `;charset=x` it is).
    let cut = limits.max_mime + 1;
    let marker = t
        .get(cut..)
        .and_then(|r| r.iter().find(|&&b| b != b' '))
        .map(|&b| if b == b';' { b';' } else { b'x' });
    let t = &t[..t.len().min(cut)];
    let mut v = Vec::new();
    if t.first() == Some(&b';') {
        v.extend_from_slice(b"text/plain");
    }
    v.extend_from_slice(&encode_c0(t));
    v.extend(marker);
    Mime::parse(&v, &limits).unwrap_or_else(|_| default())
}

/// ASCII white space (Infra): tab, line feed, form feed, carriage return, space.
fn is_ws(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | 0x0c | b'\r' | b' ')
}

/// Only U+0020: the other white space is gone (tab, line feed, carriage return)
/// or a control the URL parser has turned into `%XX` (form feed).
fn trim_spaces(mut b: &[u8]) -> &[u8] {
    while let [b' ', r @ ..] = b {
        b = r;
    }
    while let [r @ .., b' '] = b {
        b = r;
    }
    b
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Percent-decode (URL standard): `%` and two hex digits make a byte, any other
/// byte stays, so a `%` with no two digits after it is itself.
pub fn percent_decode(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        let b = input[i];
        if b == b'%'
            && let (Some(h), Some(l)) = (
                input.get(i + 1).and_then(|&c| hex(c)),
                input.get(i + 2).and_then(|&c| hex(c)),
            )
        {
            out.push(h << 4 | l);
            i += 3;
        } else {
            out.push(b);
            i += 1;
        }
    }
    out
}

fn sextet(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// The forgiving-base64 decode (Infra standard): ASCII white space is removed;
/// a length that is a multiple of four loses one or two trailing `=`; a length
/// of one more than a multiple of four, a `=` anywhere else, or a byte that is
/// not in the alphabet fails; the bits left over after the last whole byte are
/// dropped, whatever they are.
pub fn forgiving_base64(input: &[u8]) -> Option<Vec<u8>> {
    let mut data: Vec<u8> = input.iter().copied().filter(|&b| !is_ws(b)).collect();
    if data.len().is_multiple_of(4) {
        for _ in 0..2 {
            if data.last() == Some(&b'=') {
                data.pop();
            }
        }
    }
    if data.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(data.len() / 4 * 3 + 2);
    let (mut acc, mut bits) = (0u32, 0u32);
    for &b in &data {
        acc = acc << 6 | u32::from(sextet(b)?);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}
