//! A MIME reader (RFC 2045, 2046, 2231): the entity tree of a message, with
//! multiparts split by their boundary, transfer encodings undone and text
//! parts turned into UTF-8. Nesting, part count and decoded size are bounded,
//! and a body is only decoded when asked.

use crate::header::{Headers, parse_block};
use crate::text::{base64_decode_max, decode_charset, decode_words, qp_decode_max};
use crate::{Error, Limits};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

/// A `Content-Type`: `type/subtype` in lower case and its parameters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentType {
    pub media: String,
    /// Parameters in order, names in lower case, RFC 2231 forms joined and decoded.
    pub params: Vec<(String, String)>,
    /// Names whose value did not come from one plain entry: given twice, or
    /// written in an RFC 2231 form. Readers differ on what such a value is, so a
    /// multipart whose `boundary` is one of these is refused.
    pub ambiguous: Vec<String>,
}

impl ContentType {
    fn text_plain() -> ContentType {
        ContentType {
            media: String::from("text/plain"),
            params: Vec::new(),
            ambiguous: Vec::new(),
        }
    }

    pub fn param(&self, name: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn is_multipart(&self) -> bool {
        self.media.starts_with("multipart/")
    }

    pub fn is_text(&self) -> bool {
        self.media.starts_with("text/")
    }
}

const MAX_PARAMS: usize = 32;
const MAX_PARAM_LEN: usize = 4096;

/// A `Content-Type` or `Content-Disposition` value. A value that is not a
/// `type/subtype` is `text/plain`, as RFC 2045 5.2 has it for no header.
pub fn parse_content_type(value: &str) -> ContentType {
    let value = strip_comments(value);
    let (head, rest) = split_params(&value);
    let media = head.trim().to_ascii_lowercase();
    let ok = media.split_once('/').is_some_and(|(t, s)| {
        !t.is_empty()
            && !s.is_empty()
            && !s.contains('/')
            && media.bytes().all(|c| c.is_ascii_graphic())
    });
    if !ok {
        return ContentType::text_plain();
    }
    let (params, ambiguous) = parse_params(rest);
    ContentType {
        media,
        params,
        ambiguous,
    }
}

/// `s` without its RFC 5322 comments, `(...)` outside quoted strings (they
/// nest, a backslash quotes). Nesting past 16 or a comment left open drops
/// the rest of the value.
fn strip_comments(s: &str) -> String {
    if !s.contains('(') {
        return String::from(s);
    }
    let mut out = String::with_capacity(s.len());
    let (mut depth, mut quoted, mut esc) = (0u32, false, false);
    for c in s.chars() {
        if depth > 0 {
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '(' {
                depth += 1;
                if depth > 16 {
                    return out;
                }
            } else if c == ')' {
                depth -= 1;
            }
        } else if quoted {
            out.push(c);
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                quoted = false;
            }
        } else if c == '(' {
            depth = 1;
        } else {
            quoted = c == '"';
            out.push(c);
        }
    }
    out
}

/// The text before the first `;` outside a quote, and the text after it.
fn split_params(s: &str) -> (&str, &str) {
    let mut quoted = false;
    let mut esc = false;
    for (i, c) in s.char_indices() {
        match c {
            _ if esc => esc = false,
            '\\' if quoted => esc = true,
            '"' => quoted = !quoted,
            ';' if !quoted => return (&s[..i], &s[i + 1..]),
            _ => {}
        }
    }
    (s, "")
}

fn percent_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hi = (b[i + 1] as char).to_digit(16);
            let lo = (b[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// How a parameter was written (RFC 2231): `n`, `n*` or `n*0`, `n*0*`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Plain,
    Extended,
    /// A continuation segment, and whether it is percent-encoded.
    Segment(u32, bool),
}

/// `;`-separated `name=value` pairs, with RFC 2231 continuations (`name*0=`,
/// `name*1=`) joined and the extended form (`name*=utf-8''%C3%A9`) decoded.
/// A name given twice has one value: the continuations if they begin at 0
/// (read up to the first gap), else the extended form, else the first plain
/// one; and in each case the first of repeated entries. So `boundary=a;
/// boundary=b` is `a`, as it is for readers that stop at the first.
fn parse_params(mut rest: &str) -> (Vec<(String, String)>, Vec<String>) {
    let mut raw: Vec<(String, Slot, String)> = Vec::new();
    while !rest.is_empty() && raw.len() < MAX_PARAMS * 4 {
        let (item, tail) = split_params(rest);
        rest = tail;
        let Some((name, value)) = item.split_once('=') else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        if name.is_empty() || !name.bytes().all(|c| c.is_ascii_graphic()) {
            continue;
        }
        let value = value.trim();
        let value = if let Some(q) = value.strip_prefix('"') {
            let mut out = String::new();
            let mut esc = false;
            for c in q.chars() {
                if esc {
                    out.push(c);
                    esc = false;
                } else if c == '\\' {
                    esc = true;
                } else if c == '"' {
                    break;
                } else {
                    out.push(c);
                }
            }
            out
        } else {
            String::from(value)
        };
        if value.len() > MAX_PARAM_LEN {
            continue;
        }
        let (base, slot) = match name.split_once('*') {
            None => (name.clone(), Slot::Plain),
            Some((b, "")) => (String::from(b), Slot::Extended),
            Some((b, n)) => {
                let (n, ext) = match n.strip_suffix('*') {
                    Some(n) => (n, true),
                    None => (n, false),
                };
                match n.parse::<u32>() {
                    Ok(i) if i < 64 && n.bytes().all(|c| c.is_ascii_digit()) => {
                        (String::from(b), Slot::Segment(i, ext))
                    }
                    _ => continue,
                }
            }
        };
        raw.push((base, slot, value));
    }
    let mut out: Vec<(String, String)> = Vec::new();
    let mut ambiguous: Vec<String> = Vec::new();
    for (base, _, _) in &raw {
        if out.len() >= MAX_PARAMS || out.iter().any(|(n, _)| n == base) {
            continue;
        }
        let mine = || raw.iter().filter(|(n, _, _)| n == base);
        if mine().count() > 1 || mine().any(|(_, slot, _)| *slot != Slot::Plain) {
            ambiguous.push(base.clone());
        }
        out.push((base.clone(), resolve(base, &raw)));
    }
    if !rest.is_empty() {
        // The entries stopped at the cap with some left unread: one of them could
        // be a second value of any name, so no name is certain.
        ambiguous.extend(out.iter().map(|(n, _)| n.clone()));
    }
    (out, ambiguous)
}

fn resolve(base: &str, raw: &[(String, Slot, String)]) -> String {
    let find = |want: Slot| {
        raw.iter()
            .find(|(n, slot, _)| n == base && same_slot(*slot, want))
            .map(|(_, _, v)| v.as_str())
    };
    let segment = |i: u32| {
        raw.iter().find_map(|(n, slot, v)| match slot {
            Slot::Segment(j, ext) if n == base && *j == i => Some((*ext, v.as_str())),
            _ => None,
        })
    };
    if segment(0).is_some() {
        let mut bytes: Vec<u8> = Vec::new();
        let mut charset = String::new();
        let mut i = 0;
        while let Some((ext, v)) = segment(i) {
            if ext {
                let mut text = v;
                if i == 0 {
                    // charset'language'text, in segment 0 only.
                    let mut it = v.splitn(3, '\'');
                    if let (Some(cs), Some(_), Some(t)) = (it.next(), it.next(), it.next()) {
                        charset = String::from(cs);
                        text = t;
                    }
                }
                bytes.extend(percent_decode(text));
            } else {
                bytes.extend_from_slice(v.as_bytes());
            }
            i += 1;
        }
        return text_of(&charset, &bytes);
    }
    if let Some(v) = find(Slot::Extended) {
        let mut it = v.splitn(3, '\'');
        return match (it.next(), it.next(), it.next()) {
            (Some(cs), Some(_), Some(t)) => text_of(cs, &percent_decode(t)),
            _ => text_of("", &percent_decode(v)),
        };
    }
    String::from(find(Slot::Plain).unwrap_or(""))
}

fn same_slot(a: Slot, b: Slot) -> bool {
    matches!(
        (a, b),
        (Slot::Plain, Slot::Plain) | (Slot::Extended, Slot::Extended)
    )
}

fn text_of(charset: &str, bytes: &[u8]) -> String {
    if charset.is_empty() {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    decode_charset(charset, bytes).unwrap_or_else(|_| String::from_utf8_lossy(bytes).into_owned())
}

/// A `Content-Transfer-Encoding`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    /// 7bit, 8bit and binary: the bytes as they are.
    Identity,
    Base64,
    QuotedPrintable,
}

/// What an entity holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Body<'a> {
    /// The body as it is on the wire, its transfer encoding not undone.
    Leaf(&'a [u8]),
    Multipart(Vec<Part<'a>>),
    /// `message/rfc822`: the message inside.
    Message(Box<Part<'a>>),
}

/// One entity of a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part<'a> {
    pub headers: Headers,
    pub content_type: ContentType,
    pub body: Body<'a>,
    /// The bytes after the headers, as they are on the wire.
    pub raw: &'a [u8],
}

/// The entity tree of a whole message (or of one body part's bytes).
pub fn parse<'a>(raw: &'a [u8], lim: &Limits) -> Result<Part<'a>, Error> {
    let mut parts = 0;
    entity(raw, 0, &mut parts, false, lim)
}

fn entity<'a>(
    raw: &'a [u8],
    depth: usize,
    parts: &mut usize,
    digest: bool,
    lim: &Limits,
) -> Result<Part<'a>, Error> {
    if depth > lim.max_depth {
        return Err(Error::TooDeep);
    }
    *parts += 1;
    if *parts > lim.max_parts {
        return Err(Error::TooLarge("MIME parts"));
    }
    let (headers, at) = parse_block(raw, lim)?;
    let body_bytes = &raw[at.min(raw.len())..];
    let content_type = match headers.get("content-type") {
        Some(v) => parse_content_type(v),
        None if digest => ContentType {
            media: String::from("message/rfc822"),
            params: Vec::new(),
            ambiguous: Vec::new(),
        },
        None => ContentType::text_plain(),
    };
    let encoding = transfer_encoding(&headers);
    let body = if content_type.is_multipart() {
        let boundary = content_type
            .param("boundary")
            .filter(|b| valid_boundary(b))
            .filter(|_| !content_type.ambiguous.iter().any(|n| n == "boundary"))
            .ok_or(Error::Malformed("multipart without a usable boundary"))?;
        let digest = content_type.media == "multipart/digest";
        let mut children = Vec::new();
        let room = lim.max_parts.saturating_sub(*parts);
        for piece in split_multipart(body_bytes, boundary, room)? {
            children.push(entity(piece, depth + 1, parts, digest, lim)?);
        }
        Body::Multipart(children)
    } else if content_type.media == "message/rfc822" && encoding == Ok(Encoding::Identity) {
        Body::Message(Box::new(entity(body_bytes, depth + 1, parts, false, lim)?))
    } else {
        Body::Leaf(body_bytes)
    };
    Ok(Part {
        headers,
        content_type,
        body,
        raw: body_bytes,
    })
}

fn transfer_encoding(h: &Headers) -> Result<Encoding, Error> {
    let v = h
        .get("content-transfer-encoding")
        .map(|v| strip_comments(v).trim().to_ascii_lowercase());
    match v.as_deref() {
        None | Some("" | "7bit" | "8bit" | "binary") => Ok(Encoding::Identity),
        Some("base64") => Ok(Encoding::Base64),
        Some("quoted-printable") => Ok(Encoding::QuotedPrintable),
        Some(_) => Err(Error::Unsupported("transfer encoding")),
    }
}

/// RFC 2046 5.1.1: 1 to 70 characters of the boundary alphabet, no trailing space.
fn valid_boundary(b: &str) -> bool {
    (1..=70).contains(&b.len())
        && !b.ends_with(' ')
        && b.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"'()+_,-./:=? ".contains(&c))
}

/// The parts between the delimiter lines `--boundary`, up to `--boundary--`.
/// The preamble and epilogue are dropped; a message cut off before its closing
/// delimiter keeps what it had.
fn split_multipart<'a>(
    body: &'a [u8],
    boundary: &str,
    room: usize,
) -> Result<Vec<&'a [u8]>, Error> {
    let mut delim = Vec::with_capacity(boundary.len() + 2);
    delim.extend_from_slice(b"--");
    delim.extend_from_slice(boundary.as_bytes());
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let mut pos = 0;
    // Length of the line end before the line at `pos`.
    let mut prev_term = 0;
    let mut closed = false;
    while pos < body.len() && !closed {
        let (end, next, term) = match body[pos..].iter().position(|&c| c == b'\n') {
            Some(i) => {
                let cr = i > 0 && body[pos + i - 1] == b'\r';
                (pos + i - usize::from(cr), pos + i + 1, 1 + usize::from(cr))
            }
            None => (body.len(), body.len(), 0),
        };
        #[cfg(test)]
        LINES.with(|l| l.set(l.get() + 1));
        let line = &body[pos..end];
        let mut hit = None;
        if let Some(rest) = line.strip_prefix(delim.as_slice()) {
            let (last, rest) = match rest.strip_prefix(b"--") {
                Some(r) => (true, r),
                None => (false, rest),
            };
            if rest.iter().all(|&c| c == b' ' || c == b'\t') {
                hit = Some(last);
            }
        }
        if let Some(last) = hit {
            if let Some(s) = start {
                if out.len() >= room {
                    return Err(Error::TooLarge("MIME parts"));
                }
                out.push(&body[s..pos.saturating_sub(prev_term).max(s)]);
            }
            start = Some(next);
            closed = last;
            if closed {
                start = None;
            }
        }
        prev_term = term;
        pos = next;
    }
    if let Some(s) = start {
        if out.len() >= room {
            return Err(Error::TooLarge("MIME parts"));
        }
        out.push(&body[s.min(body.len())..]);
    }
    if out.is_empty() && !closed {
        return Err(Error::Malformed("multipart without a delimiter"));
    }
    Ok(out)
}

impl<'a> Part<'a> {
    /// The body with its transfer encoding undone. A multipart or a message
    /// has none: [`Error::Unsupported`]. More than `lim.max_decoded` bytes is
    /// [`Error::TooLarge`].
    pub fn decoded(&self, lim: &Limits) -> Result<Vec<u8>, Error> {
        // A forwarded message is its own bytes (it is never encoded, or it
        // would not have been read as one).
        let raw = match &self.body {
            Body::Leaf(raw) => raw,
            Body::Message(_) => &self.raw,
            Body::Multipart(_) => {
                return Err(Error::Unsupported("a part that holds parts has no body"));
            }
        };
        let max = lim.max_decoded;
        match transfer_encoding(&self.headers)? {
            // Nothing is copied that is already too big, and the other two stop
            // as soon as their output would be.
            Encoding::Identity if raw.len() > max => Err(Error::TooLarge("decoded body")),
            Encoding::Identity => Ok(raw.to_vec()),
            Encoding::Base64 => base64_decode_max(raw, max),
            Encoding::QuotedPrintable => qp_decode_max(raw, max),
        }
    }

    /// A `text/*` part as UTF-8, in its `charset` (UTF-8 when it names none).
    /// A charset this crate does not know is [`Error::Unsupported`].
    pub fn text(&self, lim: &Limits) -> Result<String, Error> {
        if !self.content_type.is_text() {
            return Err(Error::Unsupported("not a text part"));
        }
        let bytes = self.decoded(lim)?;
        decode_charset(
            self.content_type.param("charset").unwrap_or("utf-8"),
            &bytes,
        )
    }

    /// The part's file name, as the sender gave it: `Content-Disposition`'s
    /// `filename`, else `Content-Type`'s `name`, its encoded words decoded, and
    /// made safe to use as a name (see [`safe_filename`]).
    pub fn filename(&self) -> Option<String> {
        let disp = self
            .headers
            .get("content-disposition")
            .map(parse_content_type_like);
        let name = disp
            .as_ref()
            .and_then(|d| d.param("filename"))
            .or_else(|| self.content_type.param("name"))?;
        Some(safe_filename(&decode_words(name)))
    }

    /// Is this an attachment by its `Content-Disposition`?
    pub fn is_attachment(&self) -> bool {
        self.headers
            .get("content-disposition")
            .is_some_and(|d| parse_content_type_like(d).media == "attachment")
    }

    /// The first `text/plain` part in a depth-first walk (this one included).
    pub fn first_plain_text(&self) -> Option<&Part<'a>> {
        match &self.body {
            Body::Leaf(_) if self.content_type.media == "text/plain" && !self.is_attachment() => {
                Some(self)
            }
            Body::Multipart(parts) => parts.iter().find_map(|p| p.first_plain_text()),
            Body::Message(_) | Body::Leaf(_) => None,
        }
    }

    /// Every leaf that is an attachment, depth first.
    pub fn attachments(&self) -> Vec<&Part<'a>> {
        let mut out = Vec::new();
        self.collect_attachments(&mut out);
        out
    }

    fn collect_attachments<'s>(&'s self, out: &mut Vec<&'s Part<'a>>) {
        match &self.body {
            Body::Leaf(_) | Body::Message(_) if self.is_attachment() => out.push(self),
            Body::Multipart(parts) => parts.iter().for_each(|p| p.collect_attachments(out)),
            _ => {}
        }
    }
}

/// `Content-Disposition` has the shape of a `Content-Type`: a word and its
/// parameters.
fn parse_content_type_like(v: &str) -> ContentType {
    let v = strip_comments(v);
    let (head, rest) = split_params(&v);
    let (params, ambiguous) = parse_params(rest);
    ContentType {
        media: head.trim().to_ascii_lowercase(),
        params,
        ambiguous,
    }
}

/// A name that is safe to create a file with: the last path component only
/// (`/`, `\` and `:` split), no control, bidirectional, zero-width or other
/// invisible formatting characters (`invoice\u{202E}fdp.exe` would read as
/// `invoiceexe.pdf`), no leading dots, at most
/// 200 bytes; `attachment` when nothing is left.
pub fn safe_filename(name: &str) -> String {
    let base = name.rsplit(['/', '\\', ':']).next().unwrap_or("");
    let mut out: String = base
        .chars()
        .filter(|c| {
            !c.is_control() && !is_format(*c) && !matches!(c, '<' | '>' | '"' | '|' | '?' | '*')
        })
        .collect();
    out = String::from(out.trim_matches(|c: char| c == '.' || c.is_whitespace()));
    while out.len() > 200 {
        out.pop();
    }
    if out.is_empty() {
        String::from("attachment")
    } else {
        out
    }
}

/// Characters that draw nothing, or draw in another direction: Unicode's
/// format characters (category Cf, the Egyptian hieroglyph format controls
/// among them), the line and paragraph separators, and the variation and
/// Mongolian free variation selectors.
fn is_format(c: char) -> bool {
    matches!(u32::from(c),
        0x00AD | 0x0600..=0x0605 | 0x061C | 0x06DD | 0x070F | 0x0890..=0x0891 | 0x08E2
        | 0x180B..=0x180F | 0x200B..=0x200F | 0x2028..=0x202E | 0x2060..=0x2064
        | 0x2066..=0x206F | 0xFE00..=0xFE0F | 0xFEFF | 0xFFF9..=0xFFFB | 0x110BD | 0x110CD
        | 0x1BCA0..=0x1BCA3 | 0x13430..=0x1343F | 0x1D173..=0x1D17A | 0xE0001
        | 0xE0020..=0xE007F | 0xE0100..=0xE01EF)
}

#[cfg(test)]
std::thread_local! {
    /// Lines `split_multipart` has looked at (tests count work, not time).
    static LINES: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(body: &[u8], room: usize) -> (usize, Result<usize, Error>) {
        LINES.with(|l| l.set(0));
        let r = split_multipart(body, "b", room).map(|p| p.len());
        (LINES.with(core::cell::Cell::get), r)
    }

    #[test]
    fn splitting_stops_at_its_budget() {
        let mut body = Vec::new();
        for _ in 0..200_000 {
            body.extend_from_slice(b"--b\r\n");
        }
        // The budget is the parts left: nine are allowed and the tenth is
        // refused, and the rest of the body is never looked at.
        let (lines, r) = split(&body, 9);
        assert_eq!(r, Err(Error::TooLarge("MIME parts")));
        assert!(lines <= 11, "{lines} lines looked at");
        let (_, ok) = split(&body[..9 * 5], 9);
        assert_eq!(ok, Ok(9));
    }
}
