//! RFC 5322 header blocks and addresses, read under ceilings, and the checks a
//! value passes before it is written into a header.

use crate::text::{decode_words, encode_words};
use crate::{Error, Limits};
use alloc::string::String;
use alloc::vec::Vec;

/// The header fields of one entity, in order. A name keeps its case; a value
/// is unfolded, trimmed and read as UTF-8 (a byte that is not is U+FFFD).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Headers {
    fields: Vec<(String, String)>,
}

impl Headers {
    /// The first field called `name` (case does not matter).
    pub fn get(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// Every field called `name`, in order.
    pub fn get_all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.fields
            .iter()
            .filter(move |(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.fields.iter().map(|(n, v)| (n.as_str(), v.as_str()))
    }

    pub fn len(&self) -> usize {
        self.fields.len()
    }

    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }
}

/// The header block at the start of `input`, and where the body begins. Lines
/// end in CRLF or a lone LF; a CR that is not before an LF, a NUL, a line over
/// `lim.max_line`, more than `lim.max_fields` fields or `lim.max_header_bytes`
/// bytes, or a line that is not `name: value` or a continuation, is refused.
/// A block that ends without its empty line ends at the input's end.
pub fn parse_block(input: &[u8], lim: &Limits) -> Result<(Headers, usize), Error> {
    let mut fields: Vec<(String, Vec<u8>)> = Vec::new();
    let mut pos = 0;
    loop {
        if pos >= input.len() {
            break;
        }
        let rel = input[pos..].iter().position(|&c| c == b'\n');
        let (line_end, next) = match rel {
            Some(i) => (pos + i, pos + i + 1),
            None => (input.len(), input.len()),
        };
        if line_end - pos > lim.max_line {
            return Err(Error::TooLarge("header line"));
        }
        if next > lim.max_header_bytes {
            return Err(Error::TooLarge("header block"));
        }
        let raw = &input[pos..line_end];
        let line = raw.strip_suffix(b"\r").unwrap_or(raw);
        if line.contains(&b'\r') || line.contains(&0) {
            return Err(Error::Malformed("CR or NUL in a header"));
        }
        pos = next;
        if line.is_empty() {
            break;
        }
        if matches!(line[0], b' ' | b'\t') {
            let last = fields
                .last_mut()
                .ok_or(Error::Malformed("header continuation with no field"))?;
            last.1.extend_from_slice(line);
            continue;
        }
        let colon = line
            .iter()
            .position(|&c| c == b':')
            .ok_or(Error::Malformed("header line without a colon"))?;
        let name = line[..colon].trim_ascii_end();
        if name.is_empty() || !name.iter().all(|&c| (0x21..=0x7E).contains(&c)) {
            return Err(Error::Malformed("header name"));
        }
        if fields.len() >= lim.max_fields {
            return Err(Error::TooLarge("header fields"));
        }
        // Names are printable ASCII, checked above.
        let name = String::from_utf8_lossy(name).into_owned();
        fields.push((name, line[colon + 1..].to_vec()));
    }
    let fields = fields
        .into_iter()
        .map(|(n, v)| {
            let v = String::from_utf8_lossy(&v);
            (n, String::from(v.trim_matches([' ', '\t'])))
        })
        .collect();
    Ok((Headers { fields }, pos))
}

/// One mailbox: the name it is shown under and its address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mailbox {
    /// The display name, with its encoded words decoded.
    pub name: Option<String>,
    /// The local part, unquoted.
    pub local: String,
    pub domain: String,
}

fn atext(c: char) -> bool {
    c.is_ascii_alphanumeric() || "!#$%&'*+-/=?^_`{|}~".contains(c) || !c.is_ascii()
}

fn bad_char(c: char) -> bool {
    c.is_control()
}

impl Mailbox {
    /// A mailbox to write: `name` is shown, `addr` is `local@domain` and
    /// nothing else (no angle brackets, no comment, no list). A CR, LF or NUL
    /// anywhere is [`Error::Injection`].
    pub fn new(name: Option<&str>, addr: &str) -> Result<Mailbox, Error> {
        if name.is_some_and(|n| n.contains(bad_char)) || addr.contains(bad_char) {
            return Err(Error::Injection("control character in an address"));
        }
        let lim = Limits::default();
        let mut one = parse_address_list(addr, &lim)?;
        if one.len() != 1 || one[0].name.is_some() || addr.contains(['<', '>', '(', ',', ';']) {
            return Err(Error::Malformed("not a single address"));
        }
        let mut m = one.remove(0);
        m.name = name.map(String::from);
        Ok(m)
    }

    /// `local@domain`, the local part quoted when it needs it.
    pub fn addr_spec(&self) -> String {
        let mut out = String::new();
        if !self.local.is_empty()
            && self
                .local
                .split('.')
                .all(|w| !w.is_empty() && w.chars().all(atext))
        {
            out.push_str(&self.local);
        } else {
            quote_into(&mut out, &self.local);
        }
        out.push('@');
        out.push_str(&self.domain);
        out
    }

    /// The mailbox as a header value: `Name <addr>`, or `addr`. A name that is
    /// not plain ASCII becomes encoded words; one with specials is quoted.
    pub fn to_header(&self) -> String {
        let Some(name) = self.name.as_deref().filter(|n| !n.is_empty()) else {
            return self.addr_spec();
        };
        let mut out = String::new();
        if !name.is_ascii() || name.bytes().any(|c| c.is_ascii_control()) {
            out.push_str(&encode_words(name));
        } else if name.chars().all(|c| atext(c) || c == ' ') {
            out.push_str(name);
        } else {
            quote_into(&mut out, name);
        }
        out.push_str(" <");
        out.push_str(&self.addr_spec());
        out.push('>');
        out
    }
}

fn quote_into(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        if c == '"' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
}

/// Check a value that is about to be written into a header line: no CR, LF or
/// NUL, which would end the line and begin another field.
pub fn check_value(value: &str) -> Result<(), Error> {
    if value.contains(['\r', '\n', '\0']) {
        return Err(Error::Injection("CR, LF or NUL in a header value"));
    }
    Ok(())
}

struct Cursor<'a> {
    s: &'a str,
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn peek(&self) -> Option<char> {
        self.s[self.pos..].chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    /// White space and comments (which nest, and quote with a backslash).
    fn skip_cfws(&mut self) -> Result<(), Error> {
        loop {
            match self.peek() {
                Some(' ' | '\t') => {
                    self.bump();
                }
                Some('(') => {
                    let mut depth = 0u32;
                    loop {
                        match self.bump() {
                            Some('(') => {
                                depth += 1;
                                if depth > 16 {
                                    return Err(Error::TooDeep);
                                }
                            }
                            Some(')') => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            Some('\\') => {
                                self.bump();
                            }
                            Some(_) => {}
                            None => return Err(Error::Malformed("unterminated comment")),
                        }
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn quoted(&mut self) -> Result<String, Error> {
        self.bump();
        let mut out = String::new();
        loop {
            match self.bump() {
                Some('"') => return Ok(out),
                Some('\\') => out.push(self.bump().ok_or(Error::Malformed("unterminated quote"))?),
                Some(c) if bad_char(c) => return Err(Error::Malformed("control character")),
                Some(c) => out.push(c),
                None => return Err(Error::Malformed("unterminated quote")),
            }
        }
    }

    fn atom(&mut self) -> String {
        let start = self.pos;
        while self.peek().is_some_and(|c| atext(c) || c == '.') {
            self.bump();
        }
        String::from(&self.s[start..self.pos])
    }

    fn domain(&mut self) -> Result<String, Error> {
        self.skip_cfws()?;
        if self.peek() == Some('[') {
            let start = self.pos;
            self.bump();
            while let Some(c) = self.bump() {
                if c == ']' {
                    return Ok(String::from(&self.s[start..self.pos]));
                }
                if bad_char(c) || c == '[' {
                    break;
                }
            }
            return Err(Error::Malformed("domain literal"));
        }
        let d = self.atom();
        if d.is_empty() || d.starts_with('.') || d.ends_with('.') || d.contains("..") {
            return Err(Error::Malformed("domain"));
        }
        Ok(d)
    }

    /// `local-part "@" domain`, the local part's words already read.
    fn local_part(&mut self) -> Result<String, Error> {
        let mut local = String::new();
        loop {
            self.skip_cfws()?;
            match self.peek() {
                Some('"') => local.push_str(&self.quoted()?),
                Some(c) if atext(c) || c == '.' => {
                    let a = self.atom();
                    if a.contains("..") {
                        return Err(Error::Malformed("local part"));
                    }
                    local.push_str(&a);
                }
                _ => break,
            }
            self.skip_cfws()?;
            if self.peek() == Some('.') {
                // `"a"."b"`: a dot between quoted words.
                local.push('.');
                self.bump();
            } else {
                break;
            }
        }
        if local.is_empty() || local.starts_with('.') || local.ends_with('.') {
            return Err(Error::Malformed("local part"));
        }
        Ok(local)
    }

    fn addr_spec(&mut self) -> Result<(String, String), Error> {
        let local = self.local_part()?;
        self.skip_cfws()?;
        if self.bump() != Some('@') {
            return Err(Error::Malformed("address without a domain"));
        }
        Ok((local, self.domain()?))
    }
}

/// The mailboxes of an address header (`To`, `From`, ...): `name <a@b>`, `a@b`,
/// quoted names and local parts, comments, and groups (`list: a@b, c@d;`,
/// whose members are returned and whose name is dropped). More than
/// `lim.max_addresses`, a malformed address, or a control character in a local
/// part or a domain is refused; a display name's control characters become
/// U+FFFD (see [`crate::text::defuse`]).
pub fn parse_address_list(s: &str, lim: &Limits) -> Result<Vec<Mailbox>, Error> {
    if s.len() > lim.max_header_bytes {
        return Err(Error::TooLarge("address header"));
    }
    let mut c = Cursor { s, pos: 0 };
    let mut out = Vec::new();
    let mut in_group = false;
    loop {
        c.skip_cfws()?;
        match c.peek() {
            None => break,
            Some(',') => {
                c.bump();
                continue;
            }
            Some(';') if in_group => {
                c.bump();
                in_group = false;
                continue;
            }
            _ => {}
        }
        if out.len() >= lim.max_addresses {
            return Err(Error::TooLarge("addresses"));
        }
        let save = c.pos;
        // A phrase: words up to `<` (a name-addr), `:` (a group) or an `@`.
        let mut words: Vec<String> = Vec::new();
        loop {
            c.skip_cfws()?;
            match c.peek() {
                Some('"') => {
                    words.push(c.quoted()?);
                }
                Some(ch) if atext(ch) || ch == '.' => words.push(c.atom()),
                _ => break,
            }
        }
        match c.peek() {
            Some('<') => {
                c.bump();
                c.skip_cfws()?;
                // An obsolete route (`@a,@b:`) is skipped.
                if c.peek() == Some('@') {
                    while let Some(ch) = c.bump() {
                        if ch == ':' {
                            break;
                        }
                    }
                }
                let (local, domain) = c.addr_spec()?;
                c.skip_cfws()?;
                if c.bump() != Some('>') {
                    return Err(Error::Malformed("unterminated angle address"));
                }
                let name = decode_words(&words.join(" "));
                out.push(Mailbox {
                    name: Some(name).filter(|n| !n.is_empty()),
                    local,
                    domain,
                });
            }
            Some(':') if !in_group => {
                c.bump();
                in_group = true;
                continue;
            }
            Some('@') | Some(',') | Some(';') | None => {
                // A bare address: read it again as an addr-spec.
                c.pos = save;
                let (local, domain) = c.addr_spec()?;
                out.push(Mailbox {
                    name: None,
                    local,
                    domain,
                });
            }
            _ => return Err(Error::Malformed("address")),
        }
        c.skip_cfws()?;
        match c.peek() {
            None | Some(',') => {}
            Some(';') if in_group => {}
            _ => return Err(Error::Malformed("text after an address")),
        }
    }
    if in_group {
        return Err(Error::Malformed("unterminated group"));
    }
    for m in &out {
        if m.local.contains(bad_char) || m.domain.contains(bad_char) {
            return Err(Error::Malformed("control character in an address"));
        }
    }
    Ok(out)
}

/// The longest message ID taken, between its angle brackets. RFC 5322 puts
/// no smaller bound than a line's 998 octets.
pub const MAX_MSG_ID: usize = 998;

/// Whether `id` (what is between `<` and `>`) can be a message ID: not empty,
/// within [`MAX_MSG_ID`], and with no white space, control, `<` or `>`.
fn msg_id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_MSG_ID
        && !id
            .bytes()
            .any(|b| b <= b' ' || b == 0x7f || b == b'<' || b == b'>')
}

/// The `<id>`s in a `References` or `In-Reply-To` value, in order, as written
/// between the brackets: comments, phrases and malformed IDs between them
/// are skipped. Only the last `max` are kept, the nearest ancestors, and
/// how many were left out before them is returned too. Nothing is copied:
/// the IDs are counted in one pass and taken in a second.
pub fn msg_ids(value: &str, max: usize) -> (Vec<&str>, usize) {
    fn each<'a>(value: &'a str, mut f: impl FnMut(&'a str)) {
        let mut rest = value;
        while let Some(open) = rest.find('<') {
            let after = &rest[open + 1..];
            let Some(close) = after.find(['>', '<']) else {
                return;
            };
            if after.as_bytes()[close] == b'>' && msg_id_ok(&after[..close]) {
                f(&after[..close]);
            }
            rest = &after[close..];
            if let Some(next) = rest.strip_prefix('>') {
                rest = next;
            }
        }
    }
    let mut total: usize = 0;
    each(value, |_| total += 1);
    let cut = total.saturating_sub(max);
    let mut ids = Vec::with_capacity(total - cut);
    let mut seen = 0;
    each(value, |id| {
        if seen >= cut {
            ids.push(id);
        }
        seen += 1;
    });
    (ids, cut)
}

/// A `Message-ID` value's ID: the first `<id>`, or, when there are no
/// brackets, the whole value if it is one token with an `@` (as some
/// software writes it). `None` if it is missing or malformed.
pub fn message_id(value: &str) -> Option<&str> {
    if let Some(&id) = msg_ids(value, usize::MAX).0.first() {
        return Some(id);
    }
    let bare = value.trim();
    (msg_id_ok(bare) && bare.contains('@')).then_some(bare)
}
