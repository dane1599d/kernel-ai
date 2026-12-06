//! Transfer encodings (RFC 2045), charsets and encoded words (RFC 2047).

use crate::Error;
use alloc::string::String;
use alloc::vec::Vec;

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn sextet(c: u8) -> Option<u8> {
    match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Base64 (RFC 4648) to bytes. White space (line breaks included) is skipped,
/// missing padding is accepted, anything else outside the alphabet is not.
pub fn base64_decode(input: &[u8]) -> Result<Vec<u8>, Error> {
    let mut out = Vec::with_capacity(input.len() / 4 * 3 + 3);
    let (mut acc, mut n) = (0u32, 0u8);
    let mut padding = 0usize;
    for &c in input {
        match c {
            b' ' | b'\t' | b'\r' | b'\n' => continue,
            b'=' => {
                padding += 1;
                continue;
            }
            _ => {}
        }
        if padding > 0 {
            return Err(Error::Malformed("base64 data after padding"));
        }
        let v = sextet(c).ok_or(Error::Malformed("not base64"))?;
        acc = acc << 6 | u32::from(v);
        n += 1;
        if n == 4 {
            out.extend_from_slice(&[(acc >> 16) as u8, (acc >> 8) as u8, acc as u8]);
            acc = 0;
            n = 0;
        }
    }
    match n {
        0 => {}
        1 => return Err(Error::Malformed("base64 ends inside a byte")),
        2 => out.push((acc >> 4) as u8),
        _ => out.extend_from_slice(&[(acc >> 10) as u8, (acc >> 2) as u8]),
    }
    if padding > 2 {
        return Err(Error::Malformed("base64 padding"));
    }
    Ok(out)
}

/// Bytes to base64, padded, in one run.
pub fn base64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let v = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
        out.push(char::from(B64[(v >> 18) as usize & 63]));
        out.push(char::from(B64[(v >> 12) as usize & 63]));
        out.push(if chunk.len() > 1 {
            char::from(B64[(v >> 6) as usize & 63])
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            char::from(B64[v as usize & 63])
        } else {
            '='
        });
    }
    out
}

/// Base64 in lines of 76, each ended by CRLF, for a message body.
pub fn base64_lines(input: &[u8]) -> String {
    let flat = base64_encode(input);
    let mut out = String::with_capacity(flat.len() + flat.len() / 76 * 2 + 2);
    for line in flat.as_bytes().chunks(76) {
        // The alphabet is ASCII.
        out.push_str(core::str::from_utf8(line).unwrap_or(""));
        out.push_str("\r\n");
    }
    out
}

fn hex(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'A'..=b'F' => Some(c - b'A' + 10),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    }
}

/// Quoted-printable (RFC 2045 6.7) of a body: `=XX`, soft line breaks, and
/// trailing white space of a line dropped. A malformed `=` stays as written.
pub fn qp_decode(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut rest = input;
    while !rest.is_empty() {
        let (line, tail, had_nl) = match rest.iter().position(|&c| c == b'\n') {
            Some(i) => (&rest[..i], &rest[i + 1..], true),
            None => (rest, &rest[rest.len()..], false),
        };
        rest = tail;
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let mut end = line.len();
        while end > 0 && matches!(line[end - 1], b' ' | b'\t') {
            end -= 1;
        }
        let line = &line[..end];
        let (line, soft) = match line.strip_suffix(b"=") {
            Some(l) => (l, true),
            None => (line, false),
        };
        qp_run(line, false, &mut out);
        if !soft && had_nl {
            out.extend_from_slice(b"\r\n");
        }
    }
    out
}

/// The `Q` encoding of an encoded word: `_` is a space.
fn q_decode(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    qp_run(input, true, &mut out);
    out
}

fn qp_run(line: &[u8], underscore: bool, out: &mut Vec<u8>) {
    let mut i = 0;
    while i < line.len() {
        let c = line[i];
        if c == b'='
            && let (Some(h), Some(l)) = (
                line.get(i + 1).copied().and_then(hex),
                line.get(i + 2).copied().and_then(hex),
            )
        {
            out.push(h << 4 | l);
            i += 3;
            continue;
        }
        out.push(if underscore && c == b'_' { b' ' } else { c });
        i += 1;
    }
}

/// Quoted-printable for a body of text: `=XX` for what is not plain, lines of
/// at most 76, a space or tab before a line end encoded, CRLF line ends.
pub fn qp_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len() + input.len() / 4);
    let mut col = 0usize;
    let mut i = 0;
    while i < input.len() {
        let c = input[i];
        let eol = c == b'\n' || (c == b'\r' && input.get(i + 1) == Some(&b'\n'));
        if eol {
            i += if c == b'\r' { 2 } else { 1 };
            out.push_str("\r\n");
            col = 0;
            continue;
        }
        let next_is_eol = i + 1 >= input.len()
            || input[i + 1] == b'\n'
            || (input[i + 1] == b'\r' && input.get(i + 2) == Some(&b'\n'));
        let plain =
            (c == b' ' || c == b'\t') && !next_is_eol || (c.is_ascii_graphic() && c != b'=');
        let need = if plain { 1 } else { 3 };
        if col + need > 75 {
            out.push_str("=\r\n");
            col = 0;
        }
        if plain {
            out.push(char::from(c));
        } else {
            out.push('=');
            out.push(char::from(b"0123456789ABCDEF"[usize::from(c >> 4)]));
            out.push(char::from(b"0123456789ABCDEF"[usize::from(c & 15)]));
        }
        col += need;
        i += 1;
    }
    out
}

const WIN1252: [u16; 32] = [
    0x20AC, 0x81, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039,
    0x0152, 0x8D, 0x017D, 0x8F, 0x90, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014,
    0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x9D, 0x017E, 0x0178,
];

/// `bytes` in the named charset as text. The charsets are US-ASCII, UTF-8,
/// ISO-8859-1, ISO-8859-15 and windows-1252 (a few names each); another is
/// [`Error::Unsupported`], and the caller may keep the bytes. A byte that is
/// not in the charset becomes U+FFFD.
pub fn decode_charset(charset: &str, bytes: &[u8]) -> Result<String, Error> {
    let name = charset.trim().to_ascii_lowercase();
    let name = name.split('*').next().unwrap_or("");
    match name {
        "utf-8" | "utf8" => Ok(String::from_utf8_lossy(bytes).into_owned()),
        "us-ascii" | "ascii" | "ansi_x3.4-1968" | "us" => Ok(bytes
            .iter()
            .map(|&b| if b < 0x80 { char::from(b) } else { '\u{FFFD}' })
            .collect()),
        "iso-8859-1" | "iso_8859-1" | "latin1" | "l1" => {
            Ok(bytes.iter().map(|&b| char::from(b)).collect())
        }
        "iso-8859-15" | "latin-9" | "latin9" => Ok(bytes
            .iter()
            .map(|&b| match b {
                0xA4 => '\u{20AC}',
                0xA6 => '\u{0160}',
                0xA8 => '\u{0161}',
                0xB4 => '\u{017D}',
                0xB8 => '\u{017E}',
                0xBC => '\u{0152}',
                0xBD => '\u{0153}',
                0xBE => '\u{0178}',
                _ => char::from(b),
            })
            .collect()),
        "windows-1252" | "cp1252" => Ok(bytes
            .iter()
            .map(|&b| match b {
                0x80..=0x9F => {
                    char::from_u32(u32::from(WIN1252[usize::from(b - 0x80)])).unwrap_or('\u{FFFD}')
                }
                _ => char::from(b),
            })
            .collect()),
        _ => Err(Error::Unsupported("charset")),
    }
}

/// The longest header value [`decode_words`] reads; a longer one is returned
/// as it came.
const MAX_WORDS_INPUT: usize = 64 * 1024;

/// A header's text with its RFC 2047 encoded words (`=?utf-8?B?...?=`) decoded.
/// Plain text between words stays; white space between two encoded words goes.
/// A word that does not parse, or names an unsupported charset, stays as it was.
pub fn decode_words(s: &str) -> String {
    if s.len() > MAX_WORDS_INPUT || !s.contains("=?") {
        return String::from(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    let mut after_word = false;
    while let Some(start) = rest.find("=?") {
        let (before, cand) = rest.split_at(start);
        let skipped_gap = after_word && before.chars().all(|c| matches!(c, ' ' | '\t'));
        match parse_word(cand) {
            Some((text, used)) => {
                if !(after_word && skipped_gap) {
                    out.push_str(before);
                }
                out.push_str(&text);
                rest = &cand[used..];
                after_word = true;
            }
            None => {
                out.push_str(before);
                out.push_str("=?");
                rest = &cand[2..];
                after_word = false;
            }
        }
    }
    out.push_str(rest);
    out
}

/// One encoded word at the start of `s`: its text and its length.
fn parse_word(s: &str) -> Option<(String, usize)> {
    let body = s.strip_prefix("=?")?;
    let end = body.find("?=")?;
    // `?=` could close an empty text: `=?cs?B??=`.
    let inner = &body[..end];
    let mut it = inner.splitn(3, '?');
    let charset = it.next()?;
    let enc = it.next()?;
    let text = it.next()?;
    if charset.is_empty() || text.contains([' ', '\t', '\r', '\n']) {
        return None;
    }
    let raw = match enc {
        "B" | "b" => base64_decode(text.as_bytes()).ok()?,
        "Q" | "q" => q_decode(text.as_bytes()),
        _ => return None,
    };
    let decoded = decode_charset(charset, &raw).ok()?;
    Some((decoded, 2 + end + 2))
}

/// `s` as RFC 2047 encoded words of at most 75 characters each, `B` encoded in
/// UTF-8, joined by a folding space (`CRLF SP`).
pub fn encode_words(s: &str) -> String {
    let mut out = String::new();
    let mut chunk = String::new();
    for ch in s.chars() {
        if chunk.len() + ch.len_utf8() > 45 {
            push_word(&mut out, &chunk);
            chunk.clear();
        }
        chunk.push(ch);
    }
    if !chunk.is_empty() || out.is_empty() {
        push_word(&mut out, &chunk);
    }
    out
}

fn push_word(out: &mut String, chunk: &str) {
    if !out.is_empty() {
        out.push_str("\r\n ");
    }
    out.push_str("=?utf-8?B?");
    out.push_str(&base64_encode(chunk.as_bytes()));
    out.push_str("?=");
}
