//! Content lines, shared by iCalendar and vCard: unfolding (RFC 5545 3.1),
//! the name, parameters and value of a line, and TEXT escapes.

use crate::{Error, Limits};
use alloc::string::String;
use alloc::vec::Vec;

/// One content line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prop {
    /// The physical line it began on, from 1.
    pub line: usize,
    /// Upper case, without a vCard group prefix (`item1.EMAIL` is `EMAIL`).
    pub name: String,
    /// Upper-case names; a comma-separated value is one entry each, quotes
    /// removed.
    pub params: Vec<(String, String)>,
    /// The value, still escaped.
    pub value: String,
}

impl Prop {
    /// The first parameter called `name` (upper case).
    pub fn param(&self, name: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    /// The value as TEXT.
    pub fn text(&self) -> Result<String, Error> {
        unescape(&self.value, self.line)
    }
}

/// The text of `bytes`, if it is within `limits` and is text.
pub fn text(bytes: &[u8], limits: &Limits) -> Result<String, Error> {
    if bytes.len() > limits.max_bytes {
        return Err(Error::TooBig {
            bytes: bytes.len(),
            max: limits.max_bytes,
        });
    }
    let text = core::str::from_utf8(bytes).map_err(|_| Error::NotText)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.contains('\0') {
        return Err(Error::NotText);
    }
    Ok(String::from(text))
}

/// Every content line of `text`, unfolded: a line that starts with a space or
/// a tab continues the one before it, minus that character. Both CRLF and a
/// bare LF end a line. Blank lines are dropped.
pub fn read(text: &str, limits: &Limits) -> Result<Vec<Prop>, Error> {
    let mut props = Vec::new();
    let mut current: Option<(usize, String)> = None;
    for (at, raw) in text.split('\n').enumerate() {
        let number = at + 1;
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(rest) = raw.strip_prefix([' ', '\t'])
            && let Some((line, so_far)) = current.as_mut()
        {
            if so_far.len() + rest.len() > limits.max_line {
                return Err(Error::LineTooLong { line: *line });
            }
            so_far.push_str(rest);
            continue;
        }
        if let Some((line, done)) = current.take() {
            push(&mut props, line, &done, limits)?;
        }
        if raw.is_empty() {
            continue;
        }
        if raw.len() > limits.max_line {
            return Err(Error::LineTooLong { line: number });
        }
        current = Some((number, String::from(raw)));
    }
    if let Some((line, done)) = current {
        push(&mut props, line, &done, limits)?;
    }
    Ok(props)
}

fn push(props: &mut Vec<Prop>, line: usize, text: &str, limits: &Limits) -> Result<(), Error> {
    if props.len() == limits.max_properties {
        return Err(Error::TooMany {
            what: "lines",
            max: limits.max_properties,
        });
    }
    props.push(parse_line(line, text)?);
    Ok(())
}

/// `NAME;PARAM=a,"b":value`.
pub fn parse_line(line: usize, text: &str) -> Result<Prop, Error> {
    let bad = |why| Error::Bad { line, why };
    let name_end = text
        .find([';', ':'])
        .ok_or_else(|| bad("a line with no colon"))?;
    let name = &text[..name_end];
    let name = name.rsplit('.').next().unwrap_or(name);
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(bad("a line with no name"));
    }
    let mut rest = &text[name_end..];
    let mut params = Vec::new();
    while let Some(after) = rest.strip_prefix(';') {
        let at = after
            .find(['=', ':', ';'])
            .ok_or_else(|| bad("a parameter with no ="))?;
        // vCard 3.0 allows a bare type (`TEL;WORK;VOICE:...`).
        if after.as_bytes()[at] != b'=' {
            params.push((String::from("TYPE"), String::from(&after[..at])));
            rest = &after[at..];
            continue;
        }
        let eq = at;
        let pname = after[..eq].to_ascii_uppercase();
        if pname.is_empty() {
            return Err(bad("a parameter with no name"));
        }
        let mut values = &after[eq + 1..];
        loop {
            let (value, tail) = if let Some(quoted) = values.strip_prefix('"') {
                let close = quoted
                    .find('"')
                    .ok_or_else(|| bad("a parameter value with no closing quote"))?;
                (&quoted[..close], &quoted[close + 1..])
            } else {
                let end = values.find([',', ';', ':']).unwrap_or(values.len());
                (&values[..end], &values[end..])
            };
            params.push((pname.clone(), String::from(value)));
            match tail.strip_prefix(',') {
                Some(more) => values = more,
                None => {
                    rest = tail;
                    break;
                }
            }
        }
    }
    let value = rest
        .strip_prefix(':')
        .ok_or_else(|| bad("a line with no colon after its parameters"))?;
    Ok(Prop {
        line,
        name: name.to_ascii_uppercase(),
        params,
        value: String::from(value),
    })
}

/// A TEXT value: `\\`, `\;`, `\,` and `\n` or `\N` (a line break) are the
/// only escapes, and any other `\`, or one at the end, is [`Error::BadEscape`].
pub fn unescape(value: &str, line: usize) -> Result<String, Error> {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some(c @ ('\\' | ';' | ',')) => out.push(c),
            Some('n' | 'N') => out.push('\n'),
            _ => return Err(Error::BadEscape { line }),
        }
    }
    Ok(out)
}

/// `value` split at each `sep` that no backslash escapes, the escapes left in.
pub fn split(value: &str, sep: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut escaped) = (0, false);
    for (i, c) in value.char_indices() {
        match (escaped, c) {
            (true, _) => escaped = false,
            (false, '\\') => escaped = true,
            (false, c) if c == sep => {
                parts.push(&value[start..i]);
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&value[start..]);
    parts
}
