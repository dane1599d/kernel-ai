//! What a client writes: strings quoted, sets and attributes checked.

use super::types::{FetchAttr, Section};
use crate::Error;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

const MAX_ARG: usize = 8192;

/// The bytes [`quote`] writes for `bytes`, so the buffer can be made the right
/// size at once: no smaller one is left behind holding a credential.
pub(super) fn quoted_len(bytes: &[u8]) -> Result<usize, Error> {
    if bytes.len() > MAX_ARG {
        return Err(Error::TooLarge("command argument"));
    }
    Ok(bytes.len() + 2 + bytes.iter().filter(|&&c| c == b'"' || c == b'\\').count())
}

/// A quoted string (RFC 9051 4.3) appended to `out`: `"` and `\` escaped, and
/// CR, LF or NUL refused, since any of them would end the line or the string
/// and begin another command. A byte of 0x80 or more needs `utf8` (a server
/// that speaks IMAP4rev2) and must make valid UTF-8.
pub(super) fn quote(bytes: &[u8], utf8: bool, out: &mut Vec<u8>) -> Result<(), Error> {
    quoted_len(bytes)?;
    if !bytes.is_ascii() {
        if !utf8 {
            return Err(Error::Unsupported(
                "non-ASCII text needs a server with IMAP4rev2",
            ));
        }
        if core::str::from_utf8(bytes).is_err() {
            return Err(Error::Malformed("text that is not UTF-8"));
        }
    }
    if bytes.iter().any(|&c| matches!(c, b'\r' | b'\n' | 0)) {
        return Err(Error::Injection("CR, LF or NUL in a command"));
    }
    out.push(b'"');
    for &c in bytes {
        if c == b'"' || c == b'\\' {
            out.push(b'\\');
        }
        out.push(c);
    }
    out.push(b'"');
    Ok(())
}

/// A sequence set: numbers from 1 to 2^32-1 with no leading zero, and `*`,
/// joined by `:` and `,`.
pub(super) fn sequence_set(set: &str, out: &mut Vec<u8>) -> Result<(), Error> {
    let ok = !set.is_empty()
        && set.len() <= 1024
        && set.split(',').all(|range| {
            let mut ends = range.split(':');
            let a = ends.next().unwrap_or("");
            let b = ends.next();
            ends.next().is_none() && num_or_star(a) && b.is_none_or(num_or_star)
        });
    if ok {
        out.extend_from_slice(set.as_bytes());
        Ok(())
    } else {
        Err(Error::Malformed("sequence set"))
    }
}

fn num_or_star(s: &str) -> bool {
    s == "*"
        || (s.bytes().all(|c| c.is_ascii_digit())
            && !s.starts_with('0')
            && s.parse::<u32>().is_ok())
}

fn path(p: &[u32]) -> Result<String, Error> {
    if p.is_empty() || p.len() > 16 || p.contains(&0) {
        return Err(Error::Malformed("part path"));
    }
    let mut s = String::new();
    for (i, n) in p.iter().enumerate() {
        if i > 0 {
            s.push('.');
        }
        let _ = write!(s, "{n}");
    }
    Ok(s)
}

fn field_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 64 && n.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

fn section(s: &Section) -> Result<String, Error> {
    Ok(match s {
        Section::Whole => String::new(),
        Section::Header => String::from("HEADER"),
        Section::Text => String::from("TEXT"),
        Section::HeaderFields(names) => {
            if names.is_empty() || names.len() > 32 || !names.iter().all(|n| field_name(n)) {
                return Err(Error::Malformed("header field name"));
            }
            alloc::format!("HEADER.FIELDS ({})", names.join(" "))
        }
        Section::Part(p) => path(p)?,
        Section::PartMime(p) => alloc::format!("{}.MIME", path(p)?),
        Section::PartHeader(p) => alloc::format!("{}.HEADER", path(p)?),
        Section::PartText(p) => alloc::format!("{}.TEXT", path(p)?),
    })
}

/// The fetch attributes: `(A B C)`.
pub(super) fn fetch_attrs(attrs: &[FetchAttr], v: &mut Vec<u8>) -> Result<(), Error> {
    if attrs.is_empty() || attrs.len() > 32 {
        return Err(Error::Malformed("fetch attributes"));
    }
    let mut out = String::from("(");
    for (i, a) in attrs.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        match a {
            FetchAttr::Envelope => out.push_str("ENVELOPE"),
            FetchAttr::Flags => out.push_str("FLAGS"),
            FetchAttr::Uid => out.push_str("UID"),
            FetchAttr::InternalDate => out.push_str("INTERNALDATE"),
            FetchAttr::Size => out.push_str("RFC822.SIZE"),
            FetchAttr::BodyStructure => out.push_str("BODYSTRUCTURE"),
            FetchAttr::Body {
                section: s,
                peek,
                partial,
            } => {
                let _ = write!(
                    out,
                    "BODY{}[{}]",
                    if *peek { ".PEEK" } else { "" },
                    section(s)?
                );
                if let Some((from, len)) = partial {
                    if *len == 0 {
                        return Err(Error::Malformed("a partial fetch of no bytes"));
                    }
                    let _ = write!(out, "<{from}.{len}>");
                }
            }
        }
    }
    out.push(')');
    v.extend_from_slice(out.as_bytes());
    Ok(())
}
