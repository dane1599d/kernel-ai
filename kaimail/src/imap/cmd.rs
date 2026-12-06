//! What a client writes: strings quoted, sets and attributes checked.

use super::types::{FetchAttr, Section};
use crate::Error;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

const MAX_ARG: usize = 8192;

/// A quoted string (RFC 9051 4.3): `"`, `\` escaped, and CR, LF or NUL refused,
/// since any of them would end the line or the string and begin another
/// command.
pub(super) fn quote(bytes: &[u8]) -> Result<Vec<u8>, Error> {
    if bytes.len() > MAX_ARG {
        return Err(Error::TooLarge("command argument"));
    }
    let mut out = Vec::with_capacity(bytes.len() + 2);
    out.push(b'"');
    for &c in bytes {
        match c {
            b'\r' | b'\n' | 0 => return Err(Error::Injection("CR, LF or NUL in a command")),
            b'"' | b'\\' => {
                out.push(b'\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(b'"');
    Ok(out)
}

/// A sequence set: numbers, `*`, `:` and `,`, in a shape that parses.
pub(super) fn sequence_set(set: &str) -> Result<Vec<u8>, Error> {
    let ok = !set.is_empty()
        && set.len() <= 1024
        && set.split(',').all(|range| {
            let mut ends = range.split(':');
            let a = ends.next().unwrap_or("");
            let b = ends.next();
            ends.next().is_none() && num_or_star(a) && b.is_none_or(num_or_star)
        });
    if ok {
        Ok(set.as_bytes().to_vec())
    } else {
        Err(Error::Malformed("sequence set"))
    }
}

fn num_or_star(s: &str) -> bool {
    s == "*"
        || (!s.is_empty() && s.len() <= 10 && s.bytes().all(|c| c.is_ascii_digit()) && s != "0")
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
pub(super) fn fetch_attrs(attrs: &[FetchAttr]) -> Result<Vec<u8>, Error> {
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
                    let _ = write!(out, "<{from}.{len}>");
                }
            }
        }
    }
    out.push(')');
    Ok(out.into_bytes())
}
