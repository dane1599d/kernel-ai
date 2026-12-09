//! The byte form: `KSH` `1`, a u32 entry count, a u32 current index, each entry
//! as four length-prefixed (u32) fields (url, origin, title, state), and a
//! CRC-32 of all that before it. Numbers are little-endian.

use crate::{
    Entry, MAX_ENTRIES, MAX_ORIGIN, MAX_STATE, MAX_TITLE, MAX_TOTAL_STATE, MAX_URL, Session,
};
use alloc::string::String;
use alloc::vec::Vec;

const MAGIC: &[u8; 3] = b"KSH";
const VERSION: u8 = 1;

/// Why bytes are not a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// Shorter than its own lengths say, or than the smallest session.
    Truncated,
    /// Not this format.
    Magic,
    /// A version this code does not read.
    Version,
    /// The checksum does not match.
    Checksum,
    /// More entries than [`MAX_ENTRIES`], or a field or the states over a cap.
    TooBig,
    /// The current index is past the entries (or not 0 with none).
    Index,
    /// A text field is not UTF-8, or a URL or origin is not one that can be.
    Invalid,
    /// Bytes after the last field.
    Trailing,
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

pub(crate) fn encode(s: &Session) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    out.extend_from_slice(&(s.entries().len() as u32).to_le_bytes());
    out.extend_from_slice(&(s.index() as u32).to_le_bytes());
    for e in s.entries() {
        for f in [
            e.url.as_bytes(),
            e.origin.as_bytes(),
            e.title.as_bytes(),
            &e.state,
        ] {
            out.extend_from_slice(&(f.len() as u32).to_le_bytes());
            out.extend_from_slice(f);
        }
    }
    let crc = crc32(&out);
    out.extend_from_slice(&crc.to_le_bytes());
    out
}

struct Reader<'a> {
    b: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        if self.b.len() < n {
            return Err(DecodeError::Truncated);
        }
        let (a, rest) = self.b.split_at(n);
        self.b = rest;
        Ok(a)
    }

    fn u32(&mut self) -> Result<u32, DecodeError> {
        let a = self.take(4)?;
        Ok(u32::from_le_bytes([a[0], a[1], a[2], a[3]]))
    }

    /// A length-prefixed field of at most `max` bytes: the length is checked
    /// against the cap and against what is left before anything is copied.
    fn field(&mut self, max: usize) -> Result<&'a [u8], DecodeError> {
        let n = self.u32()? as usize;
        if n > max {
            return Err(DecodeError::TooBig);
        }
        self.take(n)
    }
}

pub(crate) fn decode(bytes: &[u8]) -> Result<Session, DecodeError> {
    // Magic, version, count, index, checksum.
    if bytes.len() < 3 + 1 + 4 + 4 + 4 {
        return Err(DecodeError::Truncated);
    }
    if &bytes[..3] != MAGIC {
        return Err(DecodeError::Magic);
    }
    let (body, tail) = bytes.split_at(bytes.len() - 4);
    if crc32(body) != u32::from_le_bytes([tail[0], tail[1], tail[2], tail[3]]) {
        return Err(DecodeError::Checksum);
    }
    if body[3] != VERSION {
        return Err(DecodeError::Version);
    }
    let mut r = Reader { b: &body[4..] };
    let count = r.u32()? as usize;
    let index = r.u32()? as usize;
    if count > MAX_ENTRIES {
        return Err(DecodeError::TooBig);
    }
    // Four length words an entry, at least: no room for the count, no memory.
    if r.b.len() < count * 16 {
        return Err(DecodeError::Truncated);
    }
    if (count == 0 && index != 0) || (count > 0 && index >= count) {
        return Err(DecodeError::Index);
    }
    let text = |b: &[u8]| {
        core::str::from_utf8(b)
            .map(String::from)
            .map_err(|_| DecodeError::Invalid)
    };
    let mut entries = Vec::with_capacity(count);
    let mut total = 0usize;
    for _ in 0..count {
        let url = text(r.field(MAX_URL)?)?;
        let origin = text(r.field(MAX_ORIGIN)?)?;
        let title = text(r.field(MAX_TITLE)?)?;
        let state = r.field(MAX_STATE)?;
        total += state.len();
        if total > MAX_TOTAL_STATE {
            return Err(DecodeError::TooBig);
        }
        if url.is_empty() || origin.is_empty() || url.chars().any(char::is_control) {
            return Err(DecodeError::Invalid);
        }
        entries.push(Entry {
            url,
            origin,
            title,
            state: state.into(),
        });
    }
    if !r.b.is_empty() {
        return Err(DecodeError::Trailing);
    }
    Ok(Session::from_parts(entries, index))
}
