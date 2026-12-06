//! Framing and reading of IMAP server responses (RFC 9051 section 9). The
//! framer decides where one response ends, with its literals, and refuses a
//! line, a literal or a response over its ceiling before waiting for the rest.

use super::Config;
use super::types::*;
use crate::Error;
use crate::header::Mailbox;
use crate::text::{decode_words, defuse};
use alloc::string::String;
use alloc::vec::Vec;

/// Where the framer is in the bytes it was given, so that a response that
/// arrives a byte at a time is scanned once, not once per piece.
#[derive(Default)]
pub(super) struct Framer {
    /// The start of the line being read, or the end of the literal awaited.
    pos: usize,
    /// Bytes counted into the response so far, literals included.
    total: usize,
    /// No line end is before this offset.
    scanned: usize,
    /// Bytes searched for a line end, over the framer's life (tests count).
    #[cfg(test)]
    pub(super) examined: usize,
}

impl Framer {
    /// The length of the first complete response in `buf`, `None` if more
    /// bytes are needed (call again with the same bytes and more). A literal
    /// announced as `{n}` at the end of a line is `n` bytes that follow; `n`
    /// over `cfg.max_literal`, the sum over `cfg.max_response`, a line over
    /// `cfg.max_line`, a line end that is not CRLF, or a literal size that is
    /// not plain digits is refused at once.
    pub(super) fn frame(&mut self, buf: &[u8], cfg: &Config) -> Result<Option<usize>, Error> {
        loop {
            if buf.len() < self.pos {
                return Ok(None);
            }
            let from = self.scanned.max(self.pos);
            let found = buf[from..]
                .iter()
                .position(|&c| c == b'\n')
                .map(|i| i + from);
            #[cfg(test)]
            {
                // What this search looked at: up to the line end, or all there is.
                self.examined += found.map_or(buf.len(), |i| i + 1) - from;
            }
            let Some(i) = found else {
                self.scanned = buf.len();
                if buf.len() - self.pos > cfg.max_line {
                    return Err(Error::TooLarge("response line"));
                }
                return Ok(None);
            };
            let len = i - self.pos;
            if len > cfg.max_line {
                return Err(Error::TooLarge("response line"));
            }
            if len == 0 || buf[i - 1] != b'\r' {
                return Err(Error::Malformed("line end is not CRLF"));
            }
            let line = &buf[self.pos..i - 1];
            let after = i + 1;
            self.total = self.total.saturating_add(len + 1);
            let announced = if takes_literal(line) {
                literal_header(line)?
            } else {
                None
            };
            match announced {
                Some(n) => {
                    if n > cfg.max_literal {
                        return Err(Error::TooLarge("literal"));
                    }
                    self.total = self.total.saturating_add(n);
                    if self.total > cfg.max_response {
                        return Err(Error::TooLarge("response"));
                    }
                    self.pos = after + n;
                    self.scanned = self.pos;
                }
                _ => {
                    if self.total > cfg.max_response {
                        return Err(Error::TooLarge("response"));
                    }
                    (self.pos, self.total, self.scanned) = (0, 0, 0);
                    return Ok(Some(after));
                }
            }
        }
    }
}

/// The size in a literal's `{n}`, the one reading both the framer and the
/// parser use: 1 to 12 digits and at most one `+` after them, nothing else.
pub(super) fn literal_size(inner: &[u8]) -> Option<usize> {
    let digits = inner.strip_suffix(b"+").unwrap_or(inner);
    if digits.is_empty() || digits.len() > 12 || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    core::str::from_utf8(digits).ok()?.parse().ok()
}

/// `Some(n)` when `line` ends in a literal's `{n}`. A `{...}` of digits and
/// `+` signs that is not a size (`{+5}`, `{5++}`) is an error, not text.
fn literal_header(line: &[u8]) -> Result<Option<usize>, Error> {
    let Some(inner) = line.strip_suffix(b"}") else {
        return Ok(None);
    };
    let Some(open) = inner.iter().rposition(|&c| c == b'{') else {
        return Ok(None);
    };
    let inner = &inner[open + 1..];
    if inner.is_empty() || !inner.iter().all(|&c| c.is_ascii_digit() || c == b'+') {
        return Ok(None);
    }
    literal_size(inner)
        .map(Some)
        .ok_or(Error::Malformed("literal size"))
}

/// A status response or a continuation holds text, never a literal.
fn takes_literal(line: &[u8]) -> bool {
    if line.first() == Some(&b'+') {
        return false;
    }
    let mut words = line.split(|&c| c == b' ').filter(|w| !w.is_empty());
    words.next();
    // The word after the tag, or after the `*`.
    let second = words.next();
    let is_status = |w: &[u8]| {
        ["OK", "NO", "BAD", "BYE", "PREAUTH"]
            .iter()
            .any(|s| w.eq_ignore_ascii_case(s.as_bytes()))
    };
    !second.is_some_and(is_status)
}

struct P<'a> {
    b: &'a [u8],
    pos: usize,
    cfg: &'a Config,
    items: usize,
}

fn lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

impl<'a> P<'a> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.pos).copied()
    }

    fn sp(&mut self) -> Result<(), Error> {
        if self.peek() == Some(b' ') {
            self.pos += 1;
            Ok(())
        } else {
            Err(Error::Malformed("expected a space"))
        }
    }

    fn crlf(&mut self) -> Result<(), Error> {
        if self.b[self.pos.min(self.b.len())..] == *b"\r\n" {
            self.pos = self.b.len();
            Ok(())
        } else {
            Err(Error::Malformed("expected the end of the response"))
        }
    }

    /// The rest of the line, without its CRLF.
    fn rest_text(&mut self) -> Result<String, Error> {
        let end = self.b.len().saturating_sub(2);
        if self.b.len() < 2 || &self.b[end..] != b"\r\n" || self.pos > end {
            return Err(Error::Malformed("response without CRLF"));
        }
        let t = lossy(&self.b[self.pos..end]);
        self.pos = self.b.len();
        if t.contains(['\r', '\n']) {
            return Err(Error::Malformed("CR or LF in response text"));
        }
        Ok(t)
    }

    /// A run of bytes that is not space, parenthesis, quote or line end.
    /// `[...]` inside the run (a section) may hold spaces and parentheses.
    fn atom(&mut self) -> Result<&'a [u8], Error> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            match c {
                b' ' | b'(' | b')' | b'"' | b'\r' | b'\n' => break,
                b'[' => {
                    let mut depth = 0;
                    while let Some(c) = self.peek() {
                        self.pos += 1;
                        match c {
                            b'[' => depth += 1,
                            b']' => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            b'\r' | b'\n' => return Err(Error::Malformed("unterminated section")),
                            _ => {}
                        }
                    }
                    if depth != 0 {
                        return Err(Error::Malformed("unterminated section"));
                    }
                }
                _ => self.pos += 1,
            }
        }
        if self.pos == start {
            return Err(Error::Malformed("expected an atom"));
        }
        Ok(&self.b[start..self.pos])
    }

    fn quoted(&mut self) -> Result<Vec<u8>, Error> {
        self.pos += 1;
        let mut out = Vec::new();
        loop {
            let c = self
                .peek()
                .ok_or(Error::Malformed("unterminated quoted string"))?;
            self.pos += 1;
            match c {
                b'"' => return Ok(out),
                b'\\' => {
                    let e = self
                        .peek()
                        .ok_or(Error::Malformed("unterminated quoted string"))?;
                    self.pos += 1;
                    out.push(e);
                }
                b'\r' | b'\n' | 0 => {
                    return Err(Error::Malformed("control character in a quoted string"));
                }
                c => out.push(c),
            }
        }
    }

    fn literal(&mut self) -> Result<Vec<u8>, Error> {
        let start = self.pos + 1;
        let close = self.b[start..]
            .iter()
            .position(|&c| c == b'}')
            .ok_or(Error::Malformed("literal"))?;
        let n =
            literal_size(&self.b[start..start + close]).ok_or(Error::Malformed("literal size"))?;
        if n > self.cfg.max_literal {
            return Err(Error::TooLarge("literal"));
        }
        let body = start + close + 1;
        if self.b.get(body..body + 2) != Some(b"\r\n") {
            return Err(Error::Malformed("literal"));
        }
        let end = (body + 2)
            .checked_add(n)
            .ok_or(Error::TooLarge("literal"))?;
        let data = self
            .b
            .get(body + 2..end)
            .ok_or(Error::Malformed("literal cut short"))?;
        self.pos = end;
        Ok(data.to_vec())
    }

    fn value(&mut self, depth: usize) -> Result<Value, Error> {
        self.items += 1;
        if self.items > self.cfg.max_items {
            return Err(Error::TooLarge("response items"));
        }
        match self.peek().ok_or(Error::Malformed("missing value"))? {
            b'(' => {
                if depth >= self.cfg.max_depth {
                    return Err(Error::TooDeep);
                }
                self.pos += 1;
                let mut list = Vec::new();
                loop {
                    match self.peek() {
                        Some(b')') => {
                            self.pos += 1;
                            return Ok(Value::List(list));
                        }
                        Some(b' ') if !list.is_empty() => self.pos += 1,
                        Some(_) => list.push(self.value(depth + 1)?),
                        None => return Err(Error::Malformed("unterminated list")),
                    }
                }
            }
            b'"' => Ok(Value::Str(self.quoted()?)),
            b'{' => Ok(Value::Str(self.literal()?)),
            _ => {
                let a = self.atom()?;
                if a.eq_ignore_ascii_case(b"NIL") {
                    Ok(Value::Nil)
                } else if a.len() < 20 && a.iter().all(u8::is_ascii_digit) {
                    let n = core::str::from_utf8(a).ok().and_then(|t| t.parse().ok());
                    Ok(n.map_or_else(|| Value::Atom(lossy(a)), Value::Number))
                } else {
                    Ok(Value::Atom(lossy(a)))
                }
            }
        }
    }

    /// An astring: an atom, a quoted string or a literal, as text.
    fn astring(&mut self) -> Result<String, Error> {
        match self.peek() {
            Some(b'"') => Ok(lossy(&self.quoted()?)),
            Some(b'{') => Ok(lossy(&self.literal()?)),
            _ => Ok(lossy(self.atom()?)),
        }
    }

    /// `[CODE args] ` if there is one.
    fn code(&mut self) -> Result<Option<Code>, Error> {
        if self.peek() != Some(b'[') {
            return Ok(None);
        }
        let start = self.pos + 1;
        let close = self.b[start..]
            .iter()
            .position(|&c| c == b']')
            .ok_or(Error::Malformed("unterminated response code"))?;
        let inner = lossy(&self.b[start..start + close]);
        self.pos = start + close + 1;
        if self.peek() == Some(b' ') {
            self.pos += 1;
        }
        let (name, arg) = inner.split_once(' ').unwrap_or((&inner, ""));
        Ok(Some(Code {
            name: name.to_ascii_uppercase(),
            arg: String::from(arg),
        }))
    }
}

fn status_of(word: &str) -> Option<Status> {
    match word.to_ascii_uppercase().as_str() {
        "OK" => Some(Status::Ok),
        "NO" => Some(Status::No),
        "BAD" => Some(Status::Bad),
        "PREAUTH" => Some(Status::PreAuth),
        "BYE" => Some(Status::Bye),
        _ => None,
    }
}

/// One complete response, as `frame` cut it.
pub(super) fn response(frame: &[u8], cfg: &Config) -> Result<Response, Error> {
    let mut p = P {
        b: frame,
        pos: 0,
        cfg,
        items: 0,
    };
    match p.peek() {
        Some(b'+') => {
            p.pos += 1;
            if p.peek() == Some(b' ') {
                p.pos += 1;
            }
            Ok(Response::Continuation(p.rest_text()?))
        }
        Some(b'*') => {
            p.pos += 1;
            p.sp()?;
            Ok(Response::Untagged(untagged(&mut p)?))
        }
        Some(_) => {
            let tag = lossy(p.atom()?);
            p.sp()?;
            let word = lossy(p.atom()?);
            let status =
                status_of(&word).ok_or(Error::Malformed("tagged response without a status"))?;
            if matches!(status, Status::PreAuth | Status::Bye) {
                return Err(Error::Malformed("status not allowed on a tagged response"));
            }
            if p.peek() == Some(b' ') {
                p.pos += 1;
            }
            let code = p.code()?;
            Ok(Response::Tagged {
                tag,
                status,
                code,
                text: p.rest_text()?,
            })
        }
        None => Err(Error::Malformed("empty response")),
    }
}

fn untagged(p: &mut P<'_>) -> Result<Untagged, Error> {
    let first = lossy(p.atom()?);
    if let Some(status) = status_of(&first) {
        if p.peek() == Some(b' ') {
            p.pos += 1;
        }
        let code = p.code()?;
        return Ok(Untagged::Status {
            status,
            code,
            text: p.rest_text()?,
        });
    }
    if let Ok(n) = first.parse::<u32>() {
        p.sp()?;
        let word = lossy(p.atom()?).to_ascii_uppercase();
        return match word.as_str() {
            "EXISTS" => {
                p.crlf()?;
                Ok(Untagged::Exists(n))
            }
            "EXPUNGE" => {
                p.crlf()?;
                Ok(Untagged::Expunge(n))
            }
            "FETCH" => {
                p.sp()?;
                let items = fetch_items(p)?;
                p.crlf()?;
                Ok(Untagged::Fetch { seq: n, items })
            }
            _ => Ok(Untagged::Other(word)),
        };
    }
    let word = first.to_ascii_uppercase();
    match word.as_str() {
        "CAPABILITY" | "ENABLED" => {
            let text = p.rest_text()?;
            let caps: Vec<String> = text.split_whitespace().map(String::from).collect();
            Ok(if word == "ENABLED" {
                Untagged::Enabled(caps)
            } else {
                Untagged::Capability(caps)
            })
        }
        "FLAGS" => {
            p.sp()?;
            let v = p.value(0)?;
            p.crlf()?;
            Ok(Untagged::Flags(strings(&v)))
        }
        "LIST" => {
            p.sp()?;
            let attrs = p.value(0)?;
            p.sp()?;
            let delim = p.value(0)?;
            p.sp()?;
            let name = p.astring()?;
            // Extended data after the name is not read.
            p.rest_text()?;
            let delimiter = match delim {
                Value::Str(s) if s.len() == 1 => Some(char::from(s[0])),
                _ => None,
            };
            Ok(Untagged::List(ListEntry {
                attributes: strings(&attrs),
                delimiter,
                name,
            }))
        }
        "STATUS" => {
            p.sp()?;
            let mailbox = p.astring()?;
            p.sp()?;
            let v = p.value(0)?;
            p.crlf()?;
            let mut items = Vec::new();
            if let Value::List(l) = v {
                for pair in l.chunks(2) {
                    if let [Value::Atom(k), Value::Number(n)] = pair {
                        items.push((k.to_ascii_uppercase(), *n));
                    }
                }
            }
            Ok(Untagged::MailboxStatus { mailbox, items })
        }
        "SEARCH" => {
            let text = p.rest_text()?;
            Ok(Untagged::Search(
                text.split_whitespace()
                    .filter_map(|n| n.parse().ok())
                    .collect(),
            ))
        }
        _ => Ok(Untagged::Other(word)),
    }
}

fn strings(v: &Value) -> Vec<String> {
    match v {
        Value::List(l) => l
            .iter()
            .filter_map(|v| match v {
                Value::Atom(a) => Some(a.clone()),
                Value::Str(s) => Some(lossy(s)),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn fetch_items(p: &mut P<'_>) -> Result<Vec<FetchItem>, Error> {
    let Value::List(list) = p.value(0)? else {
        return Err(Error::Malformed("FETCH without a list"));
    };
    let mut out = Vec::new();
    let mut it = list.into_iter();
    while let Some(name) = it.next() {
        let Value::Atom(name) = name else {
            return Err(Error::Malformed("FETCH item name"));
        };
        let value = it
            .next()
            .ok_or(Error::Malformed("FETCH item without a value"))?;
        out.push(fetch_item(&name, value));
    }
    Ok(out)
}

fn fetch_item(name: &str, value: Value) -> FetchItem {
    let upper = name.to_ascii_uppercase();
    match (upper.as_str(), &value) {
        ("FLAGS", _) => FetchItem::Flags(strings(&value)),
        ("UID", Value::Number(n)) => FetchItem::Uid(*n),
        ("RFC822.SIZE", Value::Number(n)) => FetchItem::Size(*n),
        ("INTERNALDATE", Value::Str(s)) => FetchItem::InternalDate(defuse(&lossy(s))),
        ("ENVELOPE", Value::List(l)) => match envelope(l) {
            Some(e) => FetchItem::Envelope(e),
            None => FetchItem::Other(String::from(name), value),
        },
        ("BODYSTRUCTURE" | "BODY", Value::List(_)) => FetchItem::BodyStructure(value),
        (n, v) if n.starts_with("BODY[") => {
            let close = n.find(']').unwrap_or(n.len() - 1);
            let section = String::from(&name[5..close.max(5)]);
            let origin = n[close + 1..]
                .strip_prefix('<')
                .and_then(|r| r.strip_suffix('>'))
                .and_then(|r| r.parse().ok());
            let data = match v {
                Value::Str(s) => Some(s.clone()),
                _ => None,
            };
            FetchItem::Body {
                section,
                origin,
                data,
            }
        }
        _ => FetchItem::Other(String::from(name), value),
    }
}

/// A string of an envelope, with its control characters defused.
fn text(v: &Value) -> Option<String> {
    match v {
        Value::Str(s) => Some(defuse(&lossy(s))),
        Value::Atom(a) => Some(defuse(a)),
        _ => None,
    }
}

fn addresses(v: &Value) -> Vec<Mailbox> {
    let Value::List(list) = v else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for a in list {
        // (name adl mailbox host); a group's start and end have no host.
        let Value::List(f) = a else { continue };
        let [name, _, mailbox, host] = f.as_slice() else {
            continue;
        };
        let (Some(local), Some(domain)) = (text(mailbox), text(host)) else {
            continue;
        };
        // An address with a control character in it was not an address.
        if local.contains('\u{FFFD}') || domain.contains('\u{FFFD}') {
            continue;
        }
        out.push(Mailbox {
            name: text(name)
                .map(|n| decode_words(&n))
                .filter(|n| !n.is_empty()),
            local,
            domain,
        });
    }
    out
}

fn envelope(l: &[Value]) -> Option<Envelope> {
    let [
        date,
        subject,
        from,
        sender,
        reply_to,
        to,
        cc,
        bcc,
        in_reply_to,
        message_id,
    ] = l
    else {
        return None;
    };
    Some(Envelope {
        date: text(date),
        subject: text(subject).map(|s| decode_words(&s)),
        from: addresses(from),
        sender: addresses(sender),
        reply_to: addresses(reply_to),
        to: addresses(to),
        cc: addresses(cc),
        bcc: addresses(bcc),
        in_reply_to: text(in_reply_to),
        message_id: text(message_id),
    })
}
