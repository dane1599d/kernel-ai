//! A small pull reader for the XML in office documents: elements, attributes,
//! text and CDATA, with namespaces resolved to the few this crate reads.
//!
//! It is strict where a hostile file could hurt and plain elsewhere:
//! - any `<!DOCTYPE` (so any entity declaration) is [`Error::Doctype`]: nothing
//!   is ever expanded but the five built-in entities and character references;
//! - the nesting depth, name length, attributes per element and namespace
//!   bindings are ceilings, and an attribute value over `max_value` is read as
//!   absent (it is not unescaped, and the element still parses);
//! - a character XML does not allow (NUL and the other C0 controls but tab, LF
//!   and CR, U+FFFE, U+FFFF) is refused anywhere in the part;
//! - tags must match, and the file must end with its root closed.
//!
//! It does not validate: names are checked only for the characters that would
//! make a tag ambiguous.

use crate::{Error, Limits};
use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

/// A namespace this crate reads; any other URI is [`Ns::Other`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ns {
    /// An attribute with no prefix.
    None,
    Xml,
    Word,
    Mc,
    Office,
    Text,
    Table,
    Style,
    Fo,
    Draw,
    /// WebDAV, `DAV:` (RFC 4918), read by kaidav.
    Dav,
    /// CalDAV, `urn:ietf:params:xml:ns:caldav` (RFC 4791).
    CalDav,
    /// CardDAV, `urn:ietf:params:xml:ns:carddav` (RFC 6352).
    CardDav,
    /// Apple's calendar server extensions (`getctag`).
    CalServer,
    /// SpreadsheetML, the main namespace of an `.xlsx`'s workbook, sheets,
    /// shared strings and styles (read by kaisheet).
    Sheet,
    /// Open Packaging Conventions relationships (`.rels` parts).
    PkgRels,
    /// The `r:` attributes of office documents (`r:id`).
    DocRels,
    Other,
}

impl Ns {
    /// Whether `uri` is one of the strict-OOXML names, which fold into the
    /// namespace of the transitional one beside it.
    fn strict(uri: &str) -> bool {
        uri.starts_with("http://purl.oclc.org/ooxml/")
    }

    fn of(uri: &str) -> Ns {
        const ODF: &str = "urn:oasis:names:tc:opendocument:xmlns:";
        match uri {
            "http://www.w3.org/XML/1998/namespace" => Ns::Xml,
            "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
            | "http://purl.oclc.org/ooxml/wordprocessingml/main" => Ns::Word,
            "http://schemas.openxmlformats.org/markup-compatibility/2006" => Ns::Mc,
            "DAV:" => Ns::Dav,
            "urn:ietf:params:xml:ns:caldav" => Ns::CalDav,
            "urn:ietf:params:xml:ns:carddav" => Ns::CardDav,
            "http://calendarserver.org/ns/" => Ns::CalServer,
            "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
            | "http://purl.oclc.org/ooxml/spreadsheetml/main" => Ns::Sheet,
            "http://schemas.openxmlformats.org/package/2006/relationships" => Ns::PkgRels,
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
            | "http://purl.oclc.org/ooxml/officeDocument/relationships" => Ns::DocRels,
            _ => match uri.strip_prefix(ODF) {
                Some("office:1.0") => Ns::Office,
                Some("text:1.0") => Ns::Text,
                Some("table:1.0") => Ns::Table,
                Some("style:1.0") => Ns::Style,
                Some("xsl-fo-compatible:1.0") => Ns::Fo,
                Some("drawing:1.0") => Ns::Draw,
                _ => Ns::Other,
            },
        }
    }
}

pub struct Attr<'a> {
    pub ns: Ns,
    pub local: &'a str,
    pub value: Cow<'a, str>,
}

pub struct Tag<'a> {
    pub ns: Ns,
    pub local: &'a str,
    pub attrs: Vec<Attr<'a>>,
    /// The attributes read as absent for a value past `max_value`: their
    /// namespace and local name.
    pub dropped: Vec<(Ns, &'a str)>,
}

impl Tag<'_> {
    /// Whether attribute `local` in `ns` was there with a value too long to
    /// read (so [`Tag::attr`] says none).
    pub fn was_dropped(&self, ns: Ns, local: &str) -> bool {
        self.dropped.iter().any(|&(n, l)| n == ns && l == local)
    }

    /// The value of attribute `local` in namespace `ns`.
    pub fn attr(&self, ns: Ns, local: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|a| a.ns == ns && a.local == local)
            .map(|a| &*a.value)
    }
}

pub enum Event<'a> {
    Start(Tag<'a>),
    End(Ns, &'a str),
    Text(Cow<'a, str>),
}

struct Open<'a> {
    qname: &'a str,
    ns: Ns,
    local: &'a str,
    /// How many namespace bindings were in force outside this element.
    binds: usize,
}

pub struct Reader<'a> {
    src: &'a str,
    pos: usize,
    limits: Limits,
    open: Vec<Open<'a>>,
    binds: Vec<(&'a str, Ns, bool)>,
    /// An empty element `<a/>` was just opened: its end is next.
    ending: Option<(Ns, &'a str)>,
    done: bool,
}

/// The most namespace bindings in force at once.
const MAX_BINDS: usize = 256;
/// The longest element or attribute name.
const MAX_NAME: usize = 256;

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

impl<'a> Reader<'a> {
    /// A reader over `bytes`, which must be UTF-8 (a BOM is skipped) and no
    /// longer than `limits.max_part`.
    pub fn new(bytes: &'a [u8], limits: Limits) -> Result<Reader<'a>, Error> {
        if bytes.len() > limits.max_part {
            return Err(Error::TooBig("part"));
        }
        let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        let src = core::str::from_utf8(bytes).map_err(|_| Error::BadUtf8)?;
        check_chars(src)?;
        let mut reader = Reader {
            src,
            pos: 0,
            limits,
            open: Vec::new(),
            binds: alloc::vec![("xml", Ns::Xml, false)],
            ending: None,
            done: false,
        };
        reader.declaration()?;
        Ok(reader)
    }

    /// How deep the reader is: the elements open now.
    pub fn depth(&self) -> usize {
        self.open.len()
    }

    /// `<?xml ... ?>`, which only says whether the text is UTF-8.
    fn declaration(&mut self) -> Result<(), Error> {
        let rest = self.src;
        if !(rest.starts_with("<?xml") && rest[5..].starts_with(is_space_char)) {
            return Ok(());
        }
        let end = rest.find("?>").ok_or(Error::Truncated)?;
        let body = &rest[5..end];
        if let Some(at) = body.find("encoding") {
            let value = body[at + 8..]
                .trim_start()
                .strip_prefix('=')
                .map(str::trim_start)
                .and_then(|v| v.get(1..))
                .and_then(|v| v.split(['"', '\'']).next())
                .ok_or(Error::Malformed("XML declaration"))?;
            if !value.eq_ignore_ascii_case("utf-8") {
                return Err(Error::Unsupported("encoding"));
            }
        }
        self.pos = end + 2;
        Ok(())
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    /// The next event, or `None` at the end of a complete file.
    pub fn event(&mut self) -> Result<Option<Event<'a>>, Error> {
        if let Some((ns, local)) = self.ending.take() {
            return Ok(Some(Event::End(ns, local)));
        }
        loop {
            if self.pos >= self.src.len() {
                return match (self.done, self.open.is_empty()) {
                    (true, true) => Ok(None),
                    _ => Err(Error::Truncated),
                };
            }
            let rest = self.rest();
            if !rest.starts_with('<') {
                let end = rest.find('<').unwrap_or(rest.len());
                let raw = &rest[..end];
                self.pos += end;
                if self.open.is_empty() {
                    // Between the prolog's parts and after the root: space only.
                    if raw.bytes().all(is_space) {
                        continue;
                    }
                    return Err(Error::Malformed("text outside the root element"));
                }
                return Ok(Some(Event::Text(unescape(raw, false, true)?)));
            }
            if let Some(body) = rest.strip_prefix("<!--") {
                let end = body.find("-->").ok_or(Error::Truncated)?;
                self.pos += 4 + end + 3;
            } else if let Some(body) = rest.strip_prefix("<![CDATA[") {
                if self.open.is_empty() {
                    return Err(Error::Malformed("CDATA outside the root element"));
                }
                let end = body.find("]]>").ok_or(Error::Truncated)?;
                let text = &body[..end];
                self.pos += 9 + end + 3;
                return Ok(Some(Event::Text(unescape(text, false, false)?)));
            } else if rest.starts_with("<!") {
                // `<!DOCTYPE`, and with it any `<!ENTITY`.
                return Err(match rest.get(2..9) {
                    Some(word) if word.eq_ignore_ascii_case("DOCTYPE") => Error::Doctype,
                    _ => Error::Malformed("markup declaration"),
                });
            } else if rest.starts_with("<?") {
                let end = rest.find("?>").ok_or(Error::Truncated)?;
                self.pos += end + 2;
            } else if rest.starts_with("</") {
                return self.end_tag().map(Some);
            } else {
                return self.start_tag().map(Some);
            }
        }
    }

    /// A name from here: up to a space, `=`, `>` or `/`.
    fn name(&mut self) -> Result<&'a str, Error> {
        let rest = self.rest();
        let len = rest
            .find(|c: char| {
                is_space_char(c) || matches!(c, '=' | '>' | '/' | '<' | '"' | '\'' | '&')
            })
            .unwrap_or(rest.len());
        let name = &rest[..len];
        let first = name.chars().next();
        if first.is_none_or(|c| c.is_ascii_digit() || matches!(c, '-' | '.')) {
            return Err(match rest.is_empty() {
                true => Error::Truncated,
                false => Error::Malformed("name"),
            });
        }
        if name.len() > MAX_NAME {
            return Err(Error::TooBig("name"));
        }
        self.pos += len;
        Ok(name)
    }

    fn skip_space(&mut self) {
        let rest = self.rest();
        let n = rest.bytes().take_while(|b| is_space(*b)).count();
        self.pos += n;
    }

    fn start_tag(&mut self) -> Result<Event<'a>, Error> {
        if self.done {
            return Err(Error::Malformed("a second root element"));
        }
        self.pos += 1;
        let qname = self.name()?;
        let mut raw: Vec<(&'a str, Option<Cow<'a, str>>)> = Vec::new();
        let empty = loop {
            let before = self.pos;
            self.skip_space();
            let rest = self.rest();
            if rest.is_empty() {
                return Err(Error::Truncated);
            }
            if rest.starts_with("/>") {
                self.pos += 2;
                break true;
            }
            if rest.starts_with('>') {
                self.pos += 1;
                break false;
            }
            if self.pos == before {
                return Err(Error::Malformed("space before an attribute"));
            }
            if raw.len() >= self.limits.max_attrs {
                return Err(Error::TooBig("attributes"));
            }
            let key = self.name()?;
            self.skip_space();
            if !self.rest().starts_with('=') {
                return Err(match self.rest().is_empty() {
                    true => Error::Truncated,
                    false => Error::Malformed("attribute without a value"),
                });
            }
            self.pos += 1;
            self.skip_space();
            let quote = match self.rest().chars().next() {
                Some(q @ ('"' | '\'')) => q,
                Some(_) => return Err(Error::Malformed("attribute value without quotes")),
                None => return Err(Error::Truncated),
            };
            self.pos += 1;
            let rest = self.rest();
            let end = rest.find(quote).ok_or(Error::Truncated)?;
            let value = &rest[..end];
            if value.contains('<') {
                return Err(Error::Malformed("'<' in an attribute value"));
            }
            self.pos += end + 1;
            if raw.iter().any(|(k, _)| *k == key) {
                return Err(Error::Malformed("duplicate attribute"));
            }
            // A value past the ceiling is read as absent, and not unescaped:
            // long ones are in shapes and images, which are not read.
            let value = match value.len() > self.limits.max_value {
                true => None,
                false => Some(unescape(value, true, true)?),
            };
            raw.push((key, value));
        };
        if self.open.len() >= self.limits.max_depth {
            return Err(Error::TooBig("depth"));
        }
        let outer = self.binds.len();
        for (key, value) in &raw {
            let prefix = match *key {
                "xmlns" => "",
                _ => match key.strip_prefix("xmlns:") {
                    Some(prefix) => prefix,
                    None => continue,
                },
            };
            if self.binds.len() >= MAX_BINDS {
                return Err(Error::TooBig("namespaces"));
            }
            let ns = match (value.as_deref(), prefix.is_empty()) {
                // `xmlns=""` takes the default namespace away.
                (Some(""), true) => Ns::None,
                (Some(""), false) => return Err(Error::Malformed("a prefix bound to nothing")),
                (Some(uri), _) => Ns::of(uri),
                // A URI too long to be one of ours.
                (None, _) => Ns::Other,
            };
            self.binds
                .push((prefix, ns, value.as_deref().is_some_and(Ns::strict)));
        }
        let (prefix, local) = split(qname);
        let (ns, _) = self.lookup(prefix.unwrap_or(""), prefix.is_some())?;
        let mut attrs = Vec::with_capacity(raw.len());
        let mut dropped = Vec::new();
        // Each attribute's strict flag, so that `r:id` and `s:id` bound to the
        // transitional and strict names of one namespace are not duplicates.
        let mut stricts: Vec<bool> = Vec::with_capacity(raw.len());
        for (key, value) in raw {
            if key == "xmlns" || key.starts_with("xmlns:") {
                continue;
            }
            let (prefix, local) = split(key);
            let (ns, strict) = match prefix {
                Some(p) => self.lookup(p, true)?,
                None => (Ns::None, false),
            };
            // The same name under two prefixes of one namespace is a
            // duplicate; unknown namespaces are not told apart, so not checked.
            let same = |(a, s): (&Attr, &bool)| a.ns == ns && a.local == local && *s == strict;
            if ns != Ns::Other && attrs.iter().zip(&stricts).any(same) {
                return Err(Error::Malformed("duplicate attribute"));
            }
            match value {
                Some(value) => {
                    attrs.push(Attr { ns, local, value });
                    stricts.push(strict);
                }
                None => dropped.push((ns, local)),
            }
        }
        if empty {
            self.binds.truncate(outer);
            self.ending = Some((ns, local));
            if self.open.is_empty() {
                self.done = true;
            }
        } else {
            self.open.push(Open {
                qname,
                ns,
                local,
                binds: outer,
            });
        }
        Ok(Event::Start(Tag {
            ns,
            local,
            attrs,
            dropped,
        }))
    }

    /// The namespace `prefix` is bound to; an unbound default is no namespace.
    fn lookup(&self, prefix: &str, needed: bool) -> Result<(Ns, bool), Error> {
        match self.binds.iter().rev().find(|(p, _, _)| *p == prefix) {
            Some((_, ns, strict)) => Ok((*ns, *strict)),
            None if needed => Err(Error::Malformed("unbound namespace prefix")),
            None => Ok((Ns::None, false)),
        }
    }

    fn end_tag(&mut self) -> Result<Event<'a>, Error> {
        self.pos += 2;
        let qname = self.name()?;
        self.skip_space();
        match self.rest().chars().next() {
            Some('>') => self.pos += 1,
            Some(_) => return Err(Error::Malformed("end tag")),
            None => return Err(Error::Truncated),
        }
        let open = self.open.pop().ok_or(Error::Mismatched)?;
        if open.qname != qname {
            return Err(Error::Mismatched);
        }
        self.binds.truncate(open.binds);
        if self.open.is_empty() {
            self.done = true;
        }
        Ok(Event::End(open.ns, open.local))
    }
}

fn is_space_char(c: char) -> bool {
    c.is_ascii() && is_space(c as u8)
}

fn split(name: &str) -> (Option<&str>, &str) {
    match name.split_once(':') {
        Some((prefix, local)) => (Some(prefix), local),
        None => (None, name),
    }
}

/// `raw` as the XML says to read it: line ends (CRLF, CR) are LF, in an
/// attribute a tab or line end is a space, and with `refs` the five built-in
/// entities and `&#N;` / `&#xH;` are replaced (a reference is kept as written).
fn unescape(raw: &str, attr: bool, refs: bool) -> Result<Cow<'_, str>, Error> {
    let plain = !raw
        .bytes()
        .any(|b| (refs && b == b'&') || b == b'\r' || (attr && matches!(b, b'\t' | b'\n')));
    if plain {
        return Ok(Cow::Borrowed(raw));
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(c) = rest.chars().next() {
        rest = &rest[c.len_utf8()..];
        match c {
            '&' if refs => {
                let end = rest
                    .bytes()
                    .take(12)
                    .position(|b| b == b';')
                    .ok_or(Error::BadEntity)?;
                let name = &rest[..end];
                rest = &rest[end + 1..];
                out.push(match name {
                    "lt" => '<',
                    "gt" => '>',
                    "amp" => '&',
                    "quot" => '"',
                    "apos" => '\'',
                    _ => reference(name)?,
                });
            }
            '\r' => {
                rest = rest.strip_prefix('\n').unwrap_or(rest);
                out.push(if attr { ' ' } else { '\n' });
            }
            '\t' | '\n' if attr => out.push(' '),
            c => out.push(c),
        }
    }
    Ok(Cow::Owned(out))
}

/// No NUL, no other control but tab, LF and CR, and not U+FFFE or U+FFFF,
/// anywhere in the part (XML's `Char`): the same as a reference may not name.
fn check_chars(src: &str) -> Result<(), Error> {
    let bad = src
        .bytes()
        .any(|b| b < b' ' && !matches!(b, b'\t' | b'\n' | b'\r'))
        || src.contains(['\u{FFFE}', '\u{FFFF}']);
    match bad {
        true => Err(Error::Malformed("a character XML does not allow")),
        false => Ok(()),
    }
}

/// `#N` or `#xH`: one character XML allows.
fn reference(name: &str) -> Result<char, Error> {
    let digits = name.strip_prefix('#').ok_or(Error::BadEntity)?;
    let (digits, radix) = match digits.strip_prefix('x') {
        Some(hex) => (hex, 16),
        None => (digits, 10),
    };
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
        return Err(Error::BadEntity);
    }
    let code = u32::from_str_radix(digits, radix).map_err(|_| Error::BadEntity)?;
    let c = char::from_u32(code).ok_or(Error::BadEntity)?;
    match c {
        '\t' | '\n' | '\r' => Ok(c),
        c if c < ' ' || matches!(c, '\u{FFFE}' | '\u{FFFF}') => Err(Error::BadEntity),
        c => Ok(c),
    }
}
