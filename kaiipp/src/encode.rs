//! Writing a message (RFC 8010 3.1). Every string is checked before it is
//! written: a control character is refused, a length past its type's bound is
//! refused, a name is a plain keyword.

use alloc::vec::Vec;

use crate::{Attribute, Resolution, Unit};
use crate::{Budget, Error, GroupTag, LangString, Limits, Message, Value};

const TEXT_MAX: usize = 1023;
const NAME_MAX: usize = 255;
const URI_MAX: usize = 1023;
const SHORT_MAX: usize = 63;
const OCTETS_MAX: usize = 1023;
const NAME_LEN_MAX: usize = 255;

impl Message {
    /// The message up to and including the end-of-attributes tag. A document
    /// goes after it: append it yourself, or use [`Message::encode`].
    pub fn encode_head(&self) -> Result<Vec<u8>, Error> {
        self.encode_head_with(&Limits::default())
    }

    pub fn encode_head_with(&self, lim: &Limits) -> Result<Vec<u8>, Error> {
        if !matches!(self.version.0, 1 | 2) {
            return Err(Error::BadVersion);
        }
        if self.groups.len() > lim.max_groups {
            return Err(Error::TooMany);
        }
        let mut out = Vec::with_capacity(256);
        out.extend_from_slice(&[self.version.0, self.version.1]);
        out.extend_from_slice(&self.code.to_be_bytes());
        out.extend_from_slice(&self.request_id.to_be_bytes());
        let mut budget = Budget::new(lim);
        for g in &self.groups {
            if !GroupTag::known(g.tag.0) {
                return Err(Error::BadDelimiter(g.tag.0));
            }
            out.push(g.tag.0);
            for a in &g.attributes {
                attribute(&mut out, a, 0, &mut budget)?;
            }
        }
        out.push(0x03);
        Ok(out)
    }

    /// The head and then `data`.
    pub fn encode(&self, data: &[u8]) -> Result<Vec<u8>, Error> {
        let mut out = self.encode_head()?;
        out.extend_from_slice(data);
        Ok(out)
    }
}

fn attribute(out: &mut Vec<u8>, a: &Attribute, depth: usize, b: &mut Budget) -> Result<(), Error> {
    check_name(&a.name)?;
    if a.values.is_empty() {
        return Err(Error::NoValues);
    }
    b.attr()?;
    for (i, v) in a.values.iter().enumerate() {
        b.value()?;
        value(out, if i == 0 { &a.name } else { "" }, v, depth, b)?;
    }
    Ok(())
}

fn value(
    out: &mut Vec<u8>,
    name: &str,
    v: &Value,
    depth: usize,
    b: &mut Budget,
) -> Result<(), Error> {
    match v {
        Value::Integer(n) => head(out, 0x21, name, &n.to_be_bytes()),
        Value::Enum(n) => head(out, 0x23, name, &n.to_be_bytes()),
        Value::Boolean(x) => head(out, 0x22, name, &[*x as u8]),
        Value::Octets(o) if o.len() <= OCTETS_MAX => head(out, 0x30, name, o),
        Value::Octets(_) => Err(Error::TooLong),
        Value::DateTime(d) if d.valid() => head(out, 0x31, name, &d.to_bytes()),
        Value::DateTime(_) => Err(Error::BadValue),
        Value::Resolution(r) => head(out, 0x32, name, &resolution(r)?),
        Value::Range(lo, hi) if lo <= hi => {
            let mut v = [0u8; 8];
            v[..4].copy_from_slice(&lo.to_be_bytes());
            v[4..].copy_from_slice(&hi.to_be_bytes());
            head(out, 0x33, name, &v)
        }
        Value::Range(..) => Err(Error::BadValue),
        Value::Text(s) => string(out, 0x41, name, s, TEXT_MAX, false),
        Value::Name(s) => string(out, 0x42, name, s, NAME_MAX, false),
        Value::TextLang(l) => lang_string(out, 0x35, name, l, TEXT_MAX),
        Value::NameLang(l) => lang_string(out, 0x36, name, l, NAME_MAX),
        Value::Keyword(s) => string(out, 0x44, name, s, NAME_MAX, true),
        Value::Uri(s) => string(out, 0x45, name, s, URI_MAX, true),
        Value::UriScheme(s) => string(out, 0x46, name, s, SHORT_MAX, true),
        Value::Charset(s) => string(out, 0x47, name, s, SHORT_MAX, true),
        Value::Language(s) => string(out, 0x48, name, s, SHORT_MAX, true),
        Value::MimeType(s) => {
            // Parameters are allowed (`text/plain; charset=utf-8`): spaces
            // too, but only printable ASCII.
            if !s.bytes().all(|c| (0x20..=0x7E).contains(&c)) {
                return Err(Error::Control);
            }
            string(out, 0x49, name, s, NAME_MAX, false)
        }
        Value::OutOfBand(o) => head(out, o.tag(), name, &[]),
        Value::Collection(members) => {
            b.depth(depth + 1)?;
            head(out, 0x34, name, &[])?;
            for m in members {
                check_name(&m.name)?;
                if m.values.is_empty() {
                    return Err(Error::NoValues);
                }
                b.attr()?;
                head(out, 0x4A, "", m.name.as_bytes())?;
                for mv in &m.values {
                    b.value()?;
                    value(out, "", mv, depth + 1, b)?;
                }
            }
            head(out, 0x37, "", &[])
        }
    }
}

/// One tag, name and value as the wire has them.
fn head(out: &mut Vec<u8>, tag: u8, name: &str, v: &[u8]) -> Result<(), Error> {
    if name.len() > NAME_LEN_MAX || v.len() > 0x7FFF {
        return Err(Error::TooLong);
    }
    out.push(tag);
    out.extend_from_slice(&(name.len() as u16).to_be_bytes());
    out.extend_from_slice(name.as_bytes());
    out.extend_from_slice(&(v.len() as u16).to_be_bytes());
    out.extend_from_slice(v);
    Ok(())
}

/// An attribute or member name: a plain keyword of visible ASCII.
fn check_name(s: &str) -> Result<(), Error> {
    if s.is_empty() {
        return Err(Error::EmptyName);
    }
    if s.len() > NAME_LEN_MAX {
        return Err(Error::TooLong);
    }
    if !s.bytes().all(|c| (0x21..=0x7E).contains(&c)) {
        return Err(Error::Control);
    }
    Ok(())
}

/// A string value: no control character at all, within its bound, and for the
/// types that are syntax (`plain`) visible ASCII only.
fn check_str(s: &str, max: usize, plain: bool) -> Result<(), Error> {
    if s.len() > max {
        return Err(Error::TooLong);
    }
    if s.chars().any(char::is_control) {
        return Err(Error::Control);
    }
    if plain && !s.bytes().all(|c| (0x21..=0x7E).contains(&c)) {
        return Err(Error::Control);
    }
    Ok(())
}

fn string(
    out: &mut Vec<u8>,
    tag: u8,
    name: &str,
    s: &str,
    max: usize,
    plain: bool,
) -> Result<(), Error> {
    check_str(s, max, plain)?;
    head(out, tag, name, s.as_bytes())
}

fn lang_string(
    out: &mut Vec<u8>,
    tag: u8,
    name: &str,
    l: &LangString,
    max: usize,
) -> Result<(), Error> {
    check_str(&l.language, SHORT_MAX, true)?;
    check_str(&l.text, max, false)?;
    let mut v = Vec::with_capacity(4 + l.language.len() + l.text.len());
    v.extend_from_slice(&(l.language.len() as u16).to_be_bytes());
    v.extend_from_slice(l.language.as_bytes());
    v.extend_from_slice(&(l.text.len() as u16).to_be_bytes());
    v.extend_from_slice(l.text.as_bytes());
    head(out, tag, name, &v)
}

fn resolution(r: &Resolution) -> Result<[u8; 9], Error> {
    if r.cross <= 0 || r.feed <= 0 {
        return Err(Error::BadValue);
    }
    let mut v = [0u8; 9];
    v[..4].copy_from_slice(&r.cross.to_be_bytes());
    v[4..8].copy_from_slice(&r.feed.to_be_bytes());
    v[8] = match r.unit {
        Unit::PerInch => 3,
        Unit::PerCm => 4,
    };
    Ok(v)
}
