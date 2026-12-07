//! Header lists and the field grammars the three modules share (RFC 9110
//! section 5): names and values checked as they go in, a list field split at
//! commas outside quoted strings (5.6.1), and `token` or `quoted-string`
//! directives (5.6.2, 5.6.4).

use alloc::string::String;
use alloc::vec::Vec;

/// Most header lines a list holds.
pub const MAX_HEADERS: usize = 256;
/// Longest value of one header line, in bytes.
pub const MAX_VALUE: usize = 16 * 1024;
/// Members read from one list field; the rest are not read.
pub const MAX_MEMBERS: usize = 128;
/// RFC 9111 section 1.2.2: a delta-seconds too large for the arithmetic is
/// taken as 2^31, so a number of any length is a number no larger than this.
pub const DELTA_MAX: u64 = 1 << 31;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderError {
    /// Not a `token` (RFC 9110 5.6.2).
    Name,
    /// A control byte, or a line break, in the value (5.5).
    Value,
    /// More than [`MAX_HEADERS`] lines, or a value over [`MAX_VALUE`].
    Size,
}

/// Whether `b` is a `tchar` (RFC 9110 5.6.2).
pub fn is_tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

/// Whether `s` is a `token`: one or more `tchar`.
pub fn is_token(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(is_tchar)
}

/// A header list: lines in the order they came, names compared without case
/// (RFC 9110 5.1), values trimmed of surrounding spaces and tabs (5.5).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Headers {
    lines: Vec<(String, String)>,
}

impl Headers {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a line. A name that is not a token, a value with a control byte
    /// (a tab is not one; 5.5), a value over [`MAX_VALUE`] or a list already at
    /// [`MAX_HEADERS`] is refused, and the list is unchanged.
    pub fn push(&mut self, name: &str, value: &str) -> Result<(), HeaderError> {
        if !is_token(name) {
            return Err(HeaderError::Name);
        }
        let value = value.trim_matches(|c| c == ' ' || c == '\t');
        if value.len() > MAX_VALUE || self.lines.len() >= MAX_HEADERS {
            return Err(HeaderError::Size);
        }
        if value.bytes().any(|b| (b < 0x20 && b != b'\t') || b == 0x7f) {
            return Err(HeaderError::Value);
        }
        self.lines.push((name.to_ascii_lowercase(), value.into()));
        Ok(())
    }

    pub fn from_pairs<'a>(
        pairs: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Result<Self, HeaderError> {
        let mut out = Self::new();
        for (name, value) in pairs {
            out.push(name, value)?;
        }
        Ok(out)
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Lines as (lowercase name, value).
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.lines.iter().map(|(n, v)| (n.as_str(), v.as_str()))
    }

    /// The values of every line named `name`, in order.
    pub fn get_all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.lines
            .iter()
            .filter(move |(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// The first line named `name`.
    pub fn first<'a>(&'a self, name: &str) -> Option<&'a str> {
        let name = name.to_ascii_lowercase();
        self.lines
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn contains(&self, name: &str) -> bool {
        self.first(name).is_some()
    }

    /// Every line named `name` joined with `, ` as one list field (RFC 9110
    /// 5.3), or none when there is none.
    pub fn combined(&self, name: &str) -> Option<String> {
        let mut out: Option<String> = None;
        for v in self.get_all(name) {
            match &mut out {
                Some(s) => {
                    s.push_str(", ");
                    s.push_str(v);
                }
                None => out = Some(v.into()),
            }
        }
        out
    }

    /// Removes every line named `name`.
    pub fn remove(&mut self, name: &str) {
        self.lines.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
    }

    /// Replaces every line named `name` with one, or adds it. Only a value
    /// that passed [`Headers::push`] before can be here, so it checks again.
    pub fn set(&mut self, name: &str, value: &str) -> Result<(), HeaderError> {
        let kept = self.lines.clone();
        self.remove(name);
        let out = self.push(name, value);
        if out.is_err() {
            self.lines = kept;
        }
        out
    }

    /// Bytes this list takes, for a cache's accounting.
    pub fn bytes(&self) -> usize {
        self.lines.iter().map(|(n, v)| n.len() + v.len() + 4).sum()
    }
}

/// A list field's members (RFC 9110 5.6.1): split at commas outside quoted
/// strings, trimmed, empty members dropped (a recipient must accept them). A list
/// of more than [`MAX_MEMBERS`] members is `None`, not a shorter list: a rule
/// that read only the first 128 would miss a `no-store` at the 129th, so every
/// caller decides what too many means (each one fails safe).
pub fn split_list(value: &str) -> Option<Vec<&str>> {
    split_at_outside_quotes(value, b',')
}

/// [`split_list`] for another separator.
pub fn split_at_outside_quotes(value: &str, sep: u8) -> Option<Vec<&str>> {
    let mut out = Vec::new();
    let (mut start, mut quoted, mut escaped) = (0, false, false);
    for (i, &b) in value.as_bytes().iter().enumerate() {
        if quoted {
            match (escaped, b) {
                (true, _) => escaped = false,
                (false, b'\\') => escaped = true,
                (false, b'"') => quoted = false,
                _ => {}
            }
            continue;
        }
        if b == b'"' {
            quoted = true;
        } else if b == sep {
            push_member(&mut out, &value[start..i]);
            start = i + 1;
        }
        if out.len() > MAX_MEMBERS {
            return None;
        }
    }
    push_member(&mut out, &value[start..]);
    (out.len() <= MAX_MEMBERS).then_some(out)
}

fn push_member<'a>(out: &mut Vec<&'a str>, member: &'a str) {
    let member = member.trim_matches(|c| c == ' ' || c == '\t');
    if !member.is_empty() {
        out.push(member);
    }
}

/// `quoted-string` content (RFC 9110 5.6.4): the text between the quotes with
/// each backslash pair reduced to its second byte; none when `s` is not
/// exactly one quoted string.
pub fn unquote(s: &str) -> Option<String> {
    let inner = s.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push(chars.next()?),
            '"' => return None,
            c => out.push(c),
        }
    }
    Some(out)
}

/// One `name` or `name=value` member of a directive list (RFC 9111 5.2,
/// RFC 6797 6.1): the name lowercase, the value a `token` or a `quoted-string`
/// with its quotes removed. A member that is not that is kept with `valid`
/// false, since a cache must tell a malformed directive from a missing one
/// (RFC 9111 4.2.1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Directive {
    pub name: String,
    pub value: Option<String>,
    pub valid: bool,
}

pub fn directive(member: &str) -> Directive {
    let (name, rest) = match member.split_once('=') {
        Some((n, v)) => (n, Some(v)),
        None => (member, None),
    };
    let name = name.trim_matches(|c| c == ' ' || c == '\t');
    let lower = name.to_ascii_lowercase();
    let Some(rest) = rest else {
        return Directive {
            valid: is_token(name),
            name: lower,
            value: None,
        };
    };
    let rest = rest.trim_matches(|c| c == ' ' || c == '\t');
    let value = if rest.starts_with('"') {
        unquote(rest)
    } else if is_token(rest) {
        Some(rest.into())
    } else {
        None
    };
    Directive {
        valid: is_token(name) && value.is_some(),
        name: lower,
        value,
    }
}

/// A comma-separated directive list; `None` for one of too many members.
pub fn directives(value: &str) -> Option<Vec<Directive>> {
    Some(split_list(value)?.into_iter().map(directive).collect())
}

/// `delta-seconds` (RFC 9110 5.6.1.1: digits only, no sign, no fraction; RFC 9111
/// 1.2.2: too large is [`DELTA_MAX`]). None when `s` is not that.
pub fn delta_seconds(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut n: u64 = 0;
    for b in s.bytes() {
        n = (n * 10 + u64::from(b - b'0')).min(DELTA_MAX);
    }
    Some(n)
}

/// How a directive that must appear at most once did (RFC 9111 4.2.1: with two
/// values, take the first or treat the response as stale; this module's
/// callers take the second).
#[derive(Debug, PartialEq, Eq)]
pub enum Once<'a> {
    Absent,
    One(&'a Directive),
    /// More than once with different values, or once malformed.
    Conflict,
}

pub fn once<'a>(list: &'a [Directive], name: &str) -> Once<'a> {
    let mut found: Option<&Directive> = None;
    for d in list.iter().filter(|d| d.name == name) {
        if !d.valid {
            return Once::Conflict;
        }
        match found {
            Some(first) if first.value != d.value => return Once::Conflict,
            Some(_) => {}
            None => found = Some(d),
        }
    }
    found.map_or(Once::Absent, Once::One)
}

/// Whether the list has `name`, valid or not.
pub fn has(list: &[Directive], name: &str) -> bool {
    list.iter().any(|d| d.name == name)
}
