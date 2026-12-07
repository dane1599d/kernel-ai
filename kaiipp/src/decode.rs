//! Reading a message (RFC 8010 3.1). The reader never trusts a length: each
//! one is checked against the bytes that are left before anything is taken.
//! Recursion is only for collections and is cut off at the depth limit.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{Attribute, Budget, DateTime, Error, Group, GroupTag, LangString, Limits, Message};
use crate::{OutOfBand, Resolution, Unit, Value};

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn peek(&self) -> Option<u8> {
        self.buf.get(self.pos).copied()
    }
    fn u16(&mut self) -> Result<usize, Error> {
        let b = self
            .buf
            .get(self.pos..self.pos + 2)
            .ok_or(Error::Truncated)?;
        self.pos += 2;
        Ok(u16::from_be_bytes([b[0], b[1]]) as usize)
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let end = self.pos.checked_add(n).ok_or(Error::LengthPastEnd)?;
        let b = self.buf.get(self.pos..end).ok_or(Error::LengthPastEnd)?;
        self.pos = end;
        Ok(b)
    }
    /// One tag, name and value. A delimiter tag is not an entry.
    fn entry(&mut self) -> Result<(u8, &'a [u8], &'a [u8]), Error> {
        let tag = self.peek().ok_or(Error::Truncated)?;
        if tag < 0x10 {
            return Err(Error::BadDelimiter(tag));
        }
        self.pos += 1;
        let n = self.u16()?;
        if n > 0x7FFF {
            return Err(Error::BadLength);
        }
        let name = self.take(n)?;
        let n = self.u16()?;
        if n > 0x7FFF {
            return Err(Error::BadLength);
        }
        let value = self.take(n)?;
        Ok((tag, name, value))
    }
}

impl Message {
    /// Read a message and give back what follows it (the document, if any).
    pub fn decode(buf: &[u8]) -> Result<(Message, &[u8]), Error> {
        Message::decode_with(buf, &Limits::default())
    }

    pub fn decode_with<'a>(buf: &'a [u8], lim: &Limits) -> Result<(Message, &'a [u8]), Error> {
        let mut r = Reader { buf, pos: 0 };
        let head = r.take(8).map_err(|_| Error::Truncated)?;
        if !matches!(head[0], 1 | 2) {
            return Err(Error::BadVersion);
        }
        let mut m = Message::new(
            (head[0], head[1]),
            u16::from_be_bytes([head[2], head[3]]),
            u32::from_be_bytes([head[4], head[5], head[6], head[7]]),
        );
        let mut budget = Budget::new(lim);
        loop {
            let tag = r.peek().ok_or(Error::Truncated)?;
            if tag == 0x03 {
                r.pos += 1;
                break;
            }
            if tag < 0x10 {
                if !GroupTag::known(tag) {
                    return Err(Error::BadDelimiter(tag));
                }
                if m.groups.len() >= lim.max_groups {
                    return Err(Error::TooMany);
                }
                r.pos += 1;
                m.groups.push(Group::new(GroupTag(tag)));
                continue;
            }
            let group = m.groups.last_mut().ok_or(Error::OrphanValue)?;
            let (t, name, v) = r.entry()?;
            budget.value()?;
            let val = value(&mut r, t, v, 1, &mut budget)?;
            if name.is_empty() {
                group
                    .attributes
                    .last_mut()
                    .ok_or(Error::OrphanValue)?
                    .values
                    .push(val);
            } else {
                budget.attr()?;
                group.attributes.push(Attribute {
                    name: plain(name)?,
                    values: alloc::vec![val],
                });
            }
        }
        Ok((m, &buf[r.pos..]))
    }
}

/// The value for an entry already read; a collection reads on from `r`.
fn value(r: &mut Reader, tag: u8, v: &[u8], depth: usize, b: &mut Budget) -> Result<Value, Error> {
    if tag != 0x34 {
        return scalar(tag, v);
    }
    if !v.is_empty() {
        return Err(Error::BadLength);
    }
    b.depth(depth)?;
    let mut members: Vec<Attribute> = Vec::new();
    loop {
        match r.peek() {
            Some(t) if t >= 0x10 => {}
            _ => return Err(Error::UnclosedCollection),
        }
        let (t, name, mv) = r.entry()?;
        match t {
            0x37 => {
                if !name.is_empty() || !mv.is_empty() {
                    return Err(Error::BadLength);
                }
                return Ok(Value::Collection(members));
            }
            0x4A if name.is_empty() => {
                b.attr()?;
                let mut values = Vec::new();
                while let Some(nt) = r.peek() {
                    if nt < 0x10 || nt == 0x4A || nt == 0x37 {
                        break;
                    }
                    let (t2, n2, v2) = r.entry()?;
                    if !n2.is_empty() {
                        return Err(Error::BadMember);
                    }
                    b.value()?;
                    values.push(value(r, t2, v2, depth + 1, b)?);
                }
                if values.is_empty() {
                    return Err(Error::BadMember);
                }
                members.push(Attribute {
                    name: plain(mv)?,
                    values,
                });
            }
            _ => return Err(Error::BadMember),
        }
    }
}

/// An attribute name: UTF-8, not empty, nothing a control character.
fn plain(b: &[u8]) -> Result<String, Error> {
    if b.is_empty() {
        return Err(Error::EmptyName);
    }
    let s = core::str::from_utf8(b).map_err(|_| Error::BadUtf8)?;
    if s.chars().any(char::is_control) {
        return Err(Error::Control);
    }
    Ok(s.into())
}

/// A string value of a syntax type: UTF-8 with no control character.
fn strict(b: &[u8]) -> Result<String, Error> {
    let s = core::str::from_utf8(b).map_err(|_| Error::BadUtf8)?;
    if s.chars().any(char::is_control) {
        return Err(Error::Control);
    }
    Ok(s.into())
}

/// Free text from a printer: UTF-8, with each control character shown as
/// U+FFFD rather than refused (a printer's `printer-info` may hold a tab).
fn defused(b: &[u8]) -> Result<String, Error> {
    let s = core::str::from_utf8(b).map_err(|_| Error::BadUtf8)?;
    Ok(s.chars()
        .map(|c| if c.is_control() { '\u{FFFD}' } else { c })
        .collect())
}

fn fixed<const N: usize>(v: &[u8]) -> Result<[u8; N], Error> {
    v.try_into().map_err(|_| Error::BadLength)
}

fn scalar(tag: u8, v: &[u8]) -> Result<Value, Error> {
    Ok(match tag {
        0x21 => Value::Integer(i32::from_be_bytes(fixed(v)?)),
        0x23 => Value::Enum(i32::from_be_bytes(fixed(v)?)),
        0x22 => match fixed::<1>(v)?[0] {
            0 => Value::Boolean(false),
            1 => Value::Boolean(true),
            _ => return Err(Error::BadValue),
        },
        0x30 => Value::Octets(v.to_vec()),
        0x31 => Value::DateTime(DateTime::from_bytes(fixed(v)?).ok_or(Error::BadValue)?),
        0x32 => {
            let b = fixed::<9>(v)?;
            let cross = i32::from_be_bytes([b[0], b[1], b[2], b[3]]);
            let feed = i32::from_be_bytes([b[4], b[5], b[6], b[7]]);
            let unit = match b[8] {
                3 => Unit::PerInch,
                4 => Unit::PerCm,
                _ => return Err(Error::BadValue),
            };
            if cross <= 0 || feed <= 0 {
                return Err(Error::BadValue);
            }
            Value::Resolution(Resolution { cross, feed, unit })
        }
        0x33 => {
            let b = fixed::<8>(v)?;
            let lo = i32::from_be_bytes([b[0], b[1], b[2], b[3]]);
            let hi = i32::from_be_bytes([b[4], b[5], b[6], b[7]]);
            if lo > hi {
                return Err(Error::BadValue);
            }
            Value::Range(lo, hi)
        }
        0x35 => Value::TextLang(lang_string(v)?),
        0x36 => Value::NameLang(lang_string(v)?),
        0x41 => Value::Text(defused(v)?),
        0x42 => Value::Name(defused(v)?),
        0x44 => Value::Keyword(strict(v)?),
        0x45 => Value::Uri(strict(v)?),
        0x46 => Value::UriScheme(strict(v)?),
        0x47 => Value::Charset(strict(v)?),
        0x48 => Value::Language(strict(v)?),
        0x49 => Value::MimeType(strict(v)?),
        t => match OutOfBand::from_tag(t) {
            Some(o) if v.is_empty() => Value::OutOfBand(o),
            Some(_) => return Err(Error::BadLength),
            None => return Err(Error::BadValueTag(t)),
        },
    })
}

/// A language, then a string, each with its own two-byte length, filling the
/// value exactly.
fn lang_string(v: &[u8]) -> Result<LangString, Error> {
    let mut r = Reader { buf: v, pos: 0 };
    let n = r.u16().map_err(|_| Error::BadLength)?;
    let language = strict(r.take(n).map_err(|_| Error::BadLength)?)?;
    let n = r.u16().map_err(|_| Error::BadLength)?;
    let text = defused(r.take(n).map_err(|_| Error::BadLength)?)?;
    if r.pos != v.len() {
        return Err(Error::BadLength);
    }
    Ok(LangString { language, text })
}
