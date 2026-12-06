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
    base64_decode_max(input, usize::MAX)
}

/// [`base64_decode`], stopping with [`Error::TooLarge`] as soon as the output
/// would pass `max` bytes.
pub fn base64_decode_max(input: &[u8], max: usize) -> Result<Vec<u8>, Error> {
    let mut out = Vec::with_capacity((input.len() / 4 * 3 + 3).min(max.saturating_add(3)));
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
            if out.len() > max {
                return Err(Error::TooLarge("decoded body"));
            }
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
    if out.len() > max {
        return Err(Error::TooLarge("decoded body"));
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
    // The output is never longer than the input, so this cannot fail.
    qp_decode_max(input, usize::MAX).unwrap_or_default()
}

/// [`qp_decode`], stopping with [`Error::TooLarge`] as soon as the output would
/// pass `max` bytes.
pub fn qp_decode_max(input: &[u8], max: usize) -> Result<Vec<u8>, Error> {
    let mut out = Vec::with_capacity(input.len().min(max.saturating_add(2)));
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
        // Stops inside a line, as soon as the output would pass `max`.
        if !qp_run(line, false, &mut out, max) {
            return Err(Error::TooLarge("decoded body"));
        }
        if !soft && had_nl {
            out.extend_from_slice(b"\r\n");
        }
        if out.len() > max {
            return Err(Error::TooLarge("decoded body"));
        }
    }
    Ok(out)
}

/// The `Q` encoding of an encoded word: `_` is a space.
fn q_decode(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    qp_run(input, true, &mut out, usize::MAX);
    out
}

/// Decode one line's worth into `out`; `false` once `out` would pass `max`.
fn qp_run(line: &[u8], underscore: bool, out: &mut Vec<u8>, max: usize) -> bool {
    let mut i = 0;
    while i < line.len() {
        if out.len() >= max {
            return false;
        }
        #[cfg(test)]
        tests::steps(1);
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
    true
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

/// windows-1252 for 0x80..=0x9F; 0 is a byte it does not define.
const WIN1252: [u16; 32] = [
    0x20AC, 0, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039,
    0x0152, 0, 0x017D, 0, 0, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC,
    0x2122, 0x0161, 0x203A, 0x0153, 0, 0x017E, 0x0178,
];

fn win1252(b: u8) -> char {
    match b {
        0x80..=0x9F => match WIN1252[usize::from(b - 0x80)] {
            0 => '\u{FFFD}',
            u => char::from_u32(u32::from(u)).unwrap_or('\u{FFFD}'),
        },
        _ => char::from(b),
    }
}

/// `bytes` in the named charset as text. The charsets are US-ASCII, UTF-8,
/// ISO-8859-1 (read as windows-1252, which is what its label means on the
/// web), ISO-8859-15 and windows-1252, a few names each; another is
/// [`Error::Unsupported`], and the caller may keep the bytes. A byte that is
/// not in the charset, and every C1 control (0x80..=0x9F) of the ISO ones,
/// becomes U+FFFD.
pub fn decode_charset(charset: &str, bytes: &[u8]) -> Result<String, Error> {
    let name = charset.trim().to_ascii_lowercase();
    let name = name.split('*').next().unwrap_or("");
    match name {
        "utf-8" | "utf8" => Ok(String::from_utf8_lossy(bytes).into_owned()),
        "us-ascii" | "ascii" | "ansi_x3.4-1968" | "us" => Ok(bytes
            .iter()
            .map(|&b| if b < 0x80 { char::from(b) } else { '\u{FFFD}' })
            .collect()),
        "iso-8859-1" | "iso_8859-1" | "latin1" | "l1" | "windows-1252" | "cp1252" => {
            Ok(bytes.iter().map(|&b| win1252(b)).collect())
        }
        "iso-8859-15" | "latin-9" | "latin9" => Ok(bytes
            .iter()
            .map(|&b| match b {
                0x80..=0x9F => '\u{FFFD}',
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
        _ => Err(Error::Unsupported("charset")),
    }
}

/// Control characters of a header's decoded text (C0 but TAB, DEL, C1) become
/// U+FFFD: a quoted-pair or an encoded word could carry ESC, BEL or NUL into
/// something a program prints. Bidirectional and zero-width characters are
/// left to the display layer to handle.
pub fn defuse(s: &str) -> String {
    if !s.chars().any(is_control_text) {
        return String::from(s);
    }
    s.chars()
        .map(|c| if is_control_text(c) { '\u{FFFD}' } else { c })
        .collect()
}

fn is_control_text(c: char) -> bool {
    c.is_control() && c != '\t'
}

/// The longest header value [`decode_words`] reads; a longer one is returned
/// as it came (with its control characters defused).
const MAX_WORDS_INPUT: usize = 64 * 1024;

/// A header's text with its RFC 2047 encoded words (`=?utf-8?B?...?=`) decoded.
/// Plain text between words stays; white space between two encoded words goes.
/// A word that does not parse, or names an unsupported charset, stays as it
/// was. Control characters are defused ([`defuse`]).
pub fn decode_words(s: &str) -> String {
    if s.len() > MAX_WORDS_INPUT || !s.contains("=?") {
        return defuse(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    let mut after_word = false;
    while let Some(start) = rest.find("=?") {
        let (before, cand) = rest.split_at(start);
        match parse_word(cand) {
            Some((text, used)) => {
                let between_words = after_word && before.chars().all(|c| matches!(c, ' ' | '\t'));
                if !between_words {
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
    defuse(&out)
}

/// One encoded word at the start of `s`: its text and its length. The charset
/// and the encoding are read first, then the encoded text up to the next `?`,
/// which `=` must follow (encoded text has no `?` in it, RFC 2047 2). Each
/// candidate looks no further than the next `?` after its own, so a value is
/// read in time linear in its length, whatever the length of a word.
fn parse_word(s: &str) -> Option<(String, usize)> {
    let b = s.as_bytes();
    let first = b[2..].iter().position(|&c| c == b'?');
    #[cfg(test)]
    tests::steps(first.map_or(b.len() - 2, |i| i + 1));
    let q1 = 2 + first?;
    let enc = *b.get(q1 + 1)?;
    if *b.get(q1 + 2)? != b'?' {
        return None;
    }
    let second = b[q1 + 3..].iter().position(|&c| c == b'?');
    #[cfg(test)]
    tests::steps(second.map_or(b.len() - q1 - 3, |i| i + 1));
    let q2 = q1 + 3 + second?;
    if b.get(q2 + 1) != Some(&b'=') {
        return None;
    }
    let charset = core::str::from_utf8(&b[2..q1]).ok()?;
    let text = &b[q1 + 3..q2];
    if charset.is_empty()
        || text
            .iter()
            .any(|c| matches!(c, b' ' | b'\t' | b'\r' | b'\n'))
    {
        return None;
    }
    let raw = match enc {
        b'B' | b'b' => base64_decode(text).ok()?,
        b'Q' | b'q' => q_decode(text),
        _ => return None,
    };
    let decoded = decode_charset(charset, &raw).ok()?;
    Some((decoded, q2 + 2))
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

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;
    use core::cell::Cell;

    std::thread_local! {
        static STEPS: Cell<usize> = const { Cell::new(0) };
    }

    /// Work done by the code under test: bytes it looked at or produced.
    pub(super) fn steps(n: usize) {
        STEPS.with(|s| s.set(s.get() + n));
    }

    fn counted(f: impl FnOnce()) -> usize {
        STEPS.with(|s| s.set(0));
        f();
        STEPS.with(Cell::get)
    }

    #[test]
    fn encoded_words_are_examined_a_constant_number_of_times_per_byte() {
        for s in [
            "=?a".repeat(21_000),
            "=?".repeat(30_000),
            format!("=?utf-8?Q?{}", "a".repeat(60_000)),
            format!("=?utf-8?Q?{}?=", "a".repeat(60_000)),
            "=?utf-8?B?QQ==?=".repeat(4_000),
            "=?a?B?".repeat(10_000),
            "=?a?B?=?a?B?=?".repeat(5_000),
            "?=?=?=?=".repeat(8_000),
            "=?utf-8?Q?x".repeat(5_000),
        ] {
            let work = counted(|| drop(decode_words(&s)));
            assert!(
                work <= 5 * s.len(),
                "{work} bytes examined for {} bytes",
                s.len()
            );
        }
    }

    #[test]
    fn an_encoded_word_can_be_long() {
        let long = format!("=?utf-8?B?{}?=", base64_encode("é".repeat(140).as_bytes()));
        assert!(long.len() > 256);
        assert_eq!(decode_words(&long), "é".repeat(140));
    }

    #[test]
    fn quoted_printable_stops_inside_a_line() {
        // One line of 4 MiB with a 64 KiB ceiling: refused after about 64 KiB.
        let line = "a".repeat(4 * 1024 * 1024);
        let work = counted(|| {
            assert_eq!(
                qp_decode_max(line.as_bytes(), 64 * 1024),
                Err(Error::TooLarge("decoded body"))
            );
        });
        assert!(work <= 64 * 1024 + 1, "{work}");
        // Raw under twice the ceiling, output over it, still one line.
        assert_eq!(
            qp_decode_max("=41".repeat(500).as_bytes(), 300),
            Err(Error::TooLarge("decoded body"))
        );
        assert_eq!(
            qp_decode_max("=41".repeat(500).as_bytes(), 500)
                .unwrap()
                .len(),
            500
        );
        assert_eq!(qp_decode_max(b"a=\r\nb", 2).unwrap(), b"ab");
    }
}
