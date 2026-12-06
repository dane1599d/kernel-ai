//! A MIME reader (RFC 2045, 2046, 2231): the entity tree of a message, with
//! multiparts split by their boundary, transfer encodings undone and text
//! parts turned into UTF-8. Nesting, part count and decoded size are bounded,
//! and a body is only decoded when asked.

use crate::header::{Headers, parse_block};
use crate::text::{base64_decode, decode_charset, decode_words, qp_decode};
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
}

impl ContentType {
    fn text_plain() -> ContentType {
        ContentType {
            media: String::from("text/plain"),
            params: Vec::new(),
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
    let (head, rest) = split_params(value);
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
    ContentType {
        media,
        params: parse_params(rest),
    }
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

/// `;`-separated `name=value` pairs, with RFC 2231 continuations (`name*0=`,
/// `name*1=`) joined and the extended form (`name*=utf-8''%C3%A9`) decoded.
fn parse_params(mut rest: &str) -> Vec<(String, String)> {
    // (base name, segment index, extended, value)
    let mut raw: Vec<(String, u32, bool, String)> = Vec::new();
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
        let (base, idx, ext) = match name.split_once('*') {
            None => (name.clone(), 0, false),
            Some((b, "")) => (String::from(b), 0, true),
            Some((b, n)) => {
                let (n, ext) = match n.strip_suffix('*') {
                    Some(n) => (n, true),
                    None => (n, false),
                };
                match n.parse::<u32>() {
                    Ok(i) => (String::from(b), i, ext),
                    Err(_) => continue,
                }
            }
        };
        raw.push((base, idx, ext, value));
    }
    let mut out: Vec<(String, String)> = Vec::new();
    let mut done: Vec<String> = Vec::new();
    for (base, _, _, _) in &raw {
        if done.contains(base) || out.len() >= MAX_PARAMS {
            continue;
        }
        done.push(base.clone());
        let mut segs: Vec<&(String, u32, bool, String)> =
            raw.iter().filter(|r| &r.0 == base).collect();
        segs.sort_by_key(|r| r.1);
        let mut bytes: Vec<u8> = Vec::new();
        let mut charset = String::new();
        for (n, seg) in segs.iter().enumerate() {
            if seg.2 {
                let mut v = seg.3.as_str();
                if n == 0 {
                    // charset'language'text
                    let mut it = v.splitn(3, '\'');
                    if let (Some(cs), Some(_), Some(text)) = (it.next(), it.next(), it.next()) {
                        charset = String::from(cs);
                        v = text;
                    }
                }
                bytes.extend(percent_decode(v));
            } else {
                bytes.extend_from_slice(seg.3.as_bytes());
            }
        }
        let value = if charset.is_empty() {
            String::from_utf8_lossy(&bytes).into_owned()
        } else {
            decode_charset(&charset, &bytes)
                .unwrap_or_else(|_| String::from_utf8_lossy(&bytes).into_owned())
        };
        out.push((base.clone(), value));
    }
    out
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
    let body = &raw[at.min(raw.len())..];
    let content_type = match headers.get("content-type") {
        Some(v) => parse_content_type(v),
        None if digest => ContentType {
            media: String::from("message/rfc822"),
            params: Vec::new(),
        },
        None => ContentType::text_plain(),
    };
    let encoding = transfer_encoding(&headers);
    let body = if content_type.is_multipart() {
        let boundary = content_type
            .param("boundary")
            .filter(|b| valid_boundary(b))
            .ok_or(Error::Malformed("multipart without a usable boundary"))?;
        let digest = content_type.media == "multipart/digest";
        let mut children = Vec::new();
        for piece in split_multipart(body, boundary)? {
            children.push(entity(piece, depth + 1, parts, digest, lim)?);
        }
        Body::Multipart(children)
    } else if content_type.media == "message/rfc822" && encoding == Ok(Encoding::Identity) {
        Body::Message(Box::new(entity(body, depth + 1, parts, false, lim)?))
    } else {
        Body::Leaf(body)
    };
    Ok(Part {
        headers,
        content_type,
        body,
    })
}

fn transfer_encoding(h: &Headers) -> Result<Encoding, Error> {
    let v = h
        .get("content-transfer-encoding")
        .map(|v| v.trim().to_ascii_lowercase());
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
fn split_multipart<'a>(body: &'a [u8], boundary: &str) -> Result<Vec<&'a [u8]>, Error> {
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
        let Body::Leaf(raw) = &self.body else {
            return Err(Error::Unsupported("a part that holds parts has no body"));
        };
        if raw.len() > lim.max_decoded.saturating_mul(2) {
            return Err(Error::TooLarge("body"));
        }
        let out = match transfer_encoding(&self.headers)? {
            Encoding::Identity => raw.to_vec(),
            Encoding::Base64 => base64_decode(raw)?,
            Encoding::QuotedPrintable => qp_decode(raw),
        };
        if out.len() > lim.max_decoded {
            return Err(Error::TooLarge("decoded body"));
        }
        Ok(out)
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
        self.headers.get("content-disposition").is_some_and(|d| {
            d.trim_start()
                .to_ascii_lowercase()
                .starts_with("attachment")
        })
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
            Body::Leaf(_) if self.is_attachment() => out.push(self),
            Body::Multipart(parts) => parts.iter().for_each(|p| p.collect_attachments(out)),
            _ => {}
        }
    }
}

/// `Content-Disposition` has the shape of a `Content-Type`: a word and its
/// parameters.
fn parse_content_type_like(v: &str) -> ContentType {
    let (head, rest) = split_params(v);
    ContentType {
        media: head.trim().to_ascii_lowercase(),
        params: parse_params(rest),
    }
}

/// A name that is safe to create a file with: the last path component only
/// (`/`, `\` and `:` split), no control characters, no leading dots, at most
/// 200 bytes; `attachment` when nothing is left.
pub fn safe_filename(name: &str) -> String {
    let base = name.rsplit(['/', '\\', ':']).next().unwrap_or("");
    let mut out: String = base
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | '"' | '|' | '?' | '*'))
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
