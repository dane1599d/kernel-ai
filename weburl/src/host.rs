//! Hosts (URL Standard 3): the host parser, IPv4 and IPv6 addresses, opaque
//! hosts, and their serialization.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::{self, Write};

use crate::Error;
use crate::percent::{self, Set};
use crate::punycode;

/// A URL's host.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Host {
    /// A domain, ASCII and lowercased (an IDN is in its `xn--` form).
    Domain(String),
    /// An IPv4 address.
    Ipv4(u32),
    /// An IPv6 address, as its eight 16-bit pieces.
    Ipv6([u16; 8]),
    /// A non-special URL's host: any text but the forbidden host code points,
    /// percent-encoded under the C0 control set.
    Opaque(String),
    /// The empty host (`file:///`, `sc://`).
    Empty,
}

impl fmt::Display for Host {
    /// The host serializer.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Host::Domain(s) | Host::Opaque(s) => f.write_str(s),
            Host::Empty => Ok(()),
            Host::Ipv4(a) => {
                let [a, b, c, d] = a.to_be_bytes();
                write!(f, "{a}.{b}.{c}.{d}")
            }
            Host::Ipv6(pieces) => {
                f.write_char('[')?;
                write_ipv6(pieces, f)?;
                f.write_char(']')
            }
        }
    }
}

/// The IPv6 serializer: the first longest run of two or more zero pieces is
/// `::`, every other piece lowercase hex without leading zeros.
fn write_ipv6(pieces: &[u16; 8], f: &mut impl Write) -> fmt::Result {
    let (mut best, mut best_len) = (None, 1);
    let mut i = 0;
    while i < 8 {
        let start = i;
        while i < 8 && pieces[i] == 0 {
            i += 1;
        }
        if i - start > best_len {
            (best, best_len) = (Some(start), i - start);
        }
        i += 1;
    }
    let mut ignore0 = false;
    for (i, &piece) in pieces.iter().enumerate() {
        if ignore0 && piece == 0 {
            continue;
        }
        ignore0 = false;
        if best == Some(i) {
            f.write_str(if i == 0 { "::" } else { ":" })?;
            ignore0 = true;
            continue;
        }
        write!(f, "{piece:x}")?;
        if i != 7 {
            f.write_char(':')?;
        }
    }
    Ok(())
}

/// A forbidden host code point.
pub(crate) fn forbidden_host(c: char) -> bool {
    matches!(
        c,
        '\0' | '\t'
            | '\n'
            | '\r'
            | ' '
            | '#'
            | '/'
            | ':'
            | '<'
            | '>'
            | '?'
            | '@'
            | '['
            | '\\'
            | ']'
            | '^'
            | '|'
    )
}

/// A forbidden domain code point.
fn forbidden_domain(c: char) -> bool {
    forbidden_host(c) || c <= '\u{1F}' || c == '%' || c == '\u{7F}'
}

impl Host {
    /// The host parser: `input` as a special URL's host (`opaque` false) or a
    /// non-special one's.
    pub fn parse(input: &str, opaque: bool) -> Result<Host, Error> {
        if let Some(rest) = input.strip_prefix('[') {
            let inner = rest.strip_suffix(']').ok_or(Error::Ipv6Unclosed)?;
            return parse_ipv6(inner.as_bytes()).map(Host::Ipv6);
        }
        if opaque {
            return parse_opaque(input);
        }
        if input.is_empty() {
            return Err(Error::HostMissing);
        }
        let decoded = percent::decode(input.as_bytes());
        let domain = core::str::from_utf8(&decoded).map_err(|_| Error::DomainToAscii)?;
        let ascii = domain_to_ascii(domain)?;
        if ends_in_number(&ascii) {
            return parse_ipv4(&ascii).map(Host::Ipv4);
        }
        Ok(Host::Domain(ascii))
    }
}

/// The domain parser with beStrict false. An ASCII domain is lowercased; a
/// non-ASCII one needs UTS 46 mapping, which this crate does not have yet.
fn domain_to_ascii(domain: &str) -> Result<String, Error> {
    if !domain.is_ascii() {
        return Err(Error::NeedsIdna);
    }
    let result = domain.to_ascii_lowercase();
    if result.is_empty() {
        return Err(Error::DomainToAscii);
    }
    if result
        .split('.')
        .any(|label| label.strip_prefix("xn--").is_some_and(bad_ace_label))
    {
        return Err(Error::DomainToAscii);
    }
    if result.chars().any(forbidden_domain) {
        return Err(Error::DomainInvalidCodePoint);
    }
    Ok(result)
}

/// Whether an `xn--` label's Punycode (`code`, after the prefix) is one UTS 46
/// ToASCII refuses for a reason seen without its tables: it does not decode
/// (or is past [`punycode::MAX_LABEL`]), decodes to nothing or to ASCII alone,
/// or holds a control or a noncharacter (a surrogate cannot decode at all).
/// The rest of UTS 46's checks on a decoded label (its code points' status,
/// NFC, bidi and joiners) come with the IDNA row.
fn bad_ace_label(code: &str) -> bool {
    let noncharacter =
        |c: char| matches!(u32::from(c), 0xFDD0..=0xFDEF) || u32::from(c) & 0xFFFE == 0xFFFE;
    match punycode::decode(code) {
        None => true,
        Some(chars) => {
            chars.is_empty()
                || chars.iter().all(char::is_ascii)
                || chars.iter().any(|&c| c.is_control() || noncharacter(c))
        }
    }
}

/// `domain` for display: each `xn--` label decoded from Punycode. Without the
/// UTS 46 tables the decoded labels are not checked for validity, so this is
/// for showing a host, never for comparing one. If any `xn--` label does not
/// decode to non-ASCII text, the whole domain is given back as it is: this
/// crate's choice, stricter than UTS 46's ToUnicode, which converts the other
/// labels and records an error.
pub fn domain_to_unicode(domain: &str) -> String {
    let mut out = String::new();
    for (i, label) in domain.split('.').enumerate() {
        if i > 0 {
            out.push('.');
        }
        let code = label
            .get(..4)
            .filter(|p| p.eq_ignore_ascii_case("xn--"))
            .map(|_| &label[4..]);
        match code.map(punycode::decode) {
            None => out.push_str(label),
            Some(Some(chars)) if chars.iter().any(|c| !c.is_ascii()) => out.extend(chars),
            Some(_) => return String::from(domain),
        }
    }
    out
}

/// The ends-in-a-number checker.
pub(crate) fn ends_in_number(input: &str) -> bool {
    let mut parts = input.split('.').rev();
    let mut last = parts.next().unwrap_or("");
    if last.is_empty() {
        match parts.next() {
            Some(p) => last = p,
            None => return false,
        }
    }
    if !last.is_empty() && last.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    ipv4_number(last).is_some()
}

/// The IPv4 number parser: the value (saturating at `u64::MAX`, which is
/// enough to tell it is out of range) or `None`.
fn ipv4_number(input: &str) -> Option<u64> {
    if input.is_empty() {
        return None;
    }
    let b = input.as_bytes();
    let (digits, radix) = if b.len() >= 2 && (b[..2] == *b"0x" || b[..2] == *b"0X") {
        (&b[2..], 16)
    } else if b.len() >= 2 && b[0] == b'0' {
        (&b[1..], 8)
    } else {
        (b, 10)
    };
    let mut value: u64 = 0;
    for &d in digits {
        let v = char::from(d).to_digit(radix)?;
        value = value
            .saturating_mul(u64::from(radix))
            .saturating_add(u64::from(v));
    }
    Some(value)
}

/// The IPv4 parser.
pub(crate) fn parse_ipv4(input: &str) -> Result<u32, Error> {
    let mut parts: Vec<&str> = Vec::new();
    for part in input.split('.') {
        if parts.len() == 5 {
            return Err(Error::Ipv4TooManyParts);
        }
        parts.push(part);
    }
    if parts.len() > 1 && parts.last() == Some(&"") {
        parts.pop();
    }
    if parts.len() > 4 {
        return Err(Error::Ipv4TooManyParts);
    }
    let mut numbers = [0u64; 4];
    for (n, part) in numbers.iter_mut().zip(&parts) {
        *n = ipv4_number(part).ok_or(Error::Ipv4NonNumericPart)?;
    }
    let numbers = &numbers[..parts.len()];
    let (last, rest) = numbers.split_last().ok_or(Error::Ipv4NonNumericPart)?;
    if rest.iter().any(|&n| n > 255) {
        return Err(Error::Ipv4OutOfRangePart);
    }
    if *last >= 1u64 << (8 * (5 - numbers.len())) {
        return Err(Error::Ipv4OutOfRangePart);
    }
    let mut ipv4 = *last;
    for (counter, &n) in rest.iter().enumerate() {
        ipv4 += n << (8 * (3 - counter));
    }
    Ok(ipv4 as u32)
}

/// The IPv6 parser.
pub(crate) fn parse_ipv6(input: &[u8]) -> Result<[u16; 8], Error> {
    let mut address = [0u16; 8];
    let (mut piece, mut compress, mut p) = (0usize, None, 0usize);
    let at = |p: usize| input.get(p).copied();
    if at(p) == Some(b':') {
        if at(p + 1) != Some(b':') {
            return Err(Error::Ipv6InvalidCompression);
        }
        p += 2;
        piece += 1;
        compress = Some(piece);
    }
    while let Some(c) = at(p) {
        if piece == 8 {
            return Err(Error::Ipv6TooManyPieces);
        }
        if c == b':' {
            if compress.is_some() {
                return Err(Error::Ipv6MultipleCompression);
            }
            p += 1;
            piece += 1;
            compress = Some(piece);
            continue;
        }
        let (mut value, mut length) = (0u16, 0);
        while length < 4 {
            match at(p).and_then(|c| char::from(c).to_digit(16)) {
                Some(d) => value = value * 16 + d as u16,
                None => break,
            }
            p += 1;
            length += 1;
        }
        match at(p) {
            Some(b'.') => {
                if length == 0 {
                    return Err(Error::Ipv4InIpv6InvalidCodePoint);
                }
                p -= length;
                if piece > 6 {
                    return Err(Error::Ipv4InIpv6TooManyPieces);
                }
                let mut seen = 0;
                while let Some(c) = at(p) {
                    if seen > 0 {
                        if c == b'.' && seen < 4 {
                            p += 1;
                        } else {
                            return Err(Error::Ipv4InIpv6InvalidCodePoint);
                        }
                    }
                    if !at(p).is_some_and(|c| c.is_ascii_digit()) {
                        return Err(Error::Ipv4InIpv6InvalidCodePoint);
                    }
                    let mut part: Option<u16> = None;
                    while let Some(d) = at(p).filter(u8::is_ascii_digit) {
                        let d = u16::from(d - b'0');
                        part = match part {
                            None => Some(d),
                            Some(0) => return Err(Error::Ipv4InIpv6InvalidCodePoint),
                            Some(v) => Some(v * 10 + d),
                        };
                        if part > Some(255) {
                            return Err(Error::Ipv4InIpv6OutOfRangePart);
                        }
                        p += 1;
                    }
                    address[piece] = address[piece] * 0x100 + part.unwrap_or(0);
                    seen += 1;
                    if seen == 2 || seen == 4 {
                        piece += 1;
                    }
                }
                if seen != 4 {
                    return Err(Error::Ipv4InIpv6TooFewParts);
                }
                break;
            }
            Some(b':') => {
                p += 1;
                if at(p).is_none() {
                    return Err(Error::Ipv6InvalidCodePoint);
                }
            }
            Some(_) => return Err(Error::Ipv6InvalidCodePoint),
            None => {}
        }
        address[piece] = value;
        piece += 1;
    }
    match compress {
        Some(compress) => {
            let mut swaps = piece - compress;
            piece = 7;
            while piece != 0 && swaps > 0 {
                address.swap(piece, compress + swaps - 1);
                piece -= 1;
                swaps -= 1;
            }
        }
        None if piece != 8 => return Err(Error::Ipv6TooFewPieces),
        None => {}
    }
    Ok(address)
}

/// The opaque-host parser.
fn parse_opaque(input: &str) -> Result<Host, Error> {
    if input.chars().any(forbidden_host) {
        return Err(Error::HostInvalidCodePoint);
    }
    if input.is_empty() {
        return Ok(Host::Empty);
    }
    let mut out = String::with_capacity(input.len());
    percent::encode_str(input, Set::C0Control, &mut out);
    Ok(Host::Opaque(out))
}
