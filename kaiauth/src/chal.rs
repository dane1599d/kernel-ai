//! Reading `WWW-Authenticate` and `Proxy-Authenticate` (RFC 9110 section 11).
//!
//! A header is a comma-separated list. An item is either a challenge
//! (`scheme [ token68 / auth-param, ... ]`) or another auth-param of the
//! challenge before it: `name` followed by `=` is a parameter, a word with no
//! `=` after it starts a challenge. All or nothing: any fault is an error and
//! no partial list comes back.

use alloc::string::String;
use alloc::vec::Vec;

use crate::clean::clean;
use crate::error::{Error, Limits};

/// One challenge: a scheme and either a token68 or parameters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Challenge {
    scheme: String,
    token68: Option<String>,
    params: Vec<(String, String)>,
}

impl Challenge {
    /// The scheme, lower case.
    pub fn scheme(&self) -> &str {
        &self.scheme
    }
    pub fn token68(&self) -> Option<&str> {
        self.token68.as_deref()
    }
    /// Names (lower case) and unquoted values, in order.
    pub fn params(&self) -> &[(String, String)] {
        &self.params
    }
    /// A parameter by name (case-insensitive).
    pub fn param(&self, name: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
    /// The realm exactly as sent (the protection space is keyed on this).
    pub fn realm(&self) -> Option<&str> {
        self.param("realm")
    }
    /// The realm made safe to show a person.
    pub fn realm_display(&self) -> Option<String> {
        self.realm().map(clean)
    }
}

/// The challenges in `headers` (each the value of one header line, in
/// order), at most `limits.max_challenges` in all.
pub fn parse_challenges(headers: &[&str], limits: &Limits) -> Result<Vec<Challenge>, Error> {
    let mut out: Vec<Challenge> = Vec::new();
    for h in headers {
        let mut p = P {
            s: h.as_bytes(),
            i: 0,
            lim: limits,
        };
        if h.len() > limits.max_header {
            return Err(Error::TooLong("header"));
        }
        p.list(&mut out)?;
    }
    Ok(out)
}

/// The auth-params of `Authentication-Info` (a bare list, no scheme).
pub fn parse_params(header: &str, limits: &Limits) -> Result<Vec<(String, String)>, Error> {
    if header.len() > limits.max_header {
        return Err(Error::TooLong("header"));
    }
    let mut p = P {
        s: header.as_bytes(),
        i: 0,
        lim: limits,
    };
    let mut out: Vec<(String, String)> = Vec::new();
    loop {
        p.skip_list_gap();
        if p.eof() {
            return Ok(out);
        }
        if out.len() >= limits.max_params {
            return Err(Error::TooMany("parameters"));
        }
        let (n, v) = p.param()?;
        if out.iter().any(|(k, _)| *k == n) {
            return Err(Error::DuplicateParam);
        }
        out.push((n, v));
        p.expect_sep()?;
    }
}

struct P<'a> {
    s: &'a [u8],
    i: usize,
    lim: &'a Limits,
}

fn is_tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}
fn is_t68(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"-._~+/".contains(&b)
}

impl P<'_> {
    fn eof(&self) -> bool {
        self.i >= self.s.len()
    }
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }
    fn ows(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t')) {
            self.i += 1;
        }
    }
    fn skip_list_gap(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b',')) {
            self.i += 1;
        }
    }
    /// After an item: optional space, then a comma or the end.
    fn expect_sep(&mut self) -> Result<(), Error> {
        self.ows();
        match self.peek() {
            None | Some(b',') => Ok(()),
            Some(b) if (b < 0x20 && b != b'\t') || b == 0x7F => Err(Error::BadChar),
            Some(_) => Err(Error::Malformed("expected a comma")),
        }
    }
    fn token(&mut self, what: &'static str, lower: bool) -> Result<String, Error> {
        let start = self.i;
        while let Some(b) = self.peek() {
            if is_tchar(b) {
                self.i += 1;
            } else if (b < 0x20 && b != b'\t') || b == 0x7F {
                return Err(Error::BadChar);
            } else {
                break;
            }
        }
        if self.i == start {
            return Err(match self.peek() {
                Some(b) if (b < 0x20 && b != b'\t') || b == 0x7F => Error::BadChar,
                _ => Error::EmptyToken,
            });
        }
        if self.i - start > self.lim.max_value {
            return Err(Error::TooLong(what));
        }
        // Tokens are ASCII: one allocation, lowered as it is copied.
        let mut out = String::with_capacity(self.i - start);
        for &b in &self.s[start..self.i] {
            out.push(char::from(if lower { b.to_ascii_lowercase() } else { b }));
        }
        Ok(out)
    }
    fn quoted(&mut self) -> Result<String, Error> {
        self.i += 1; // the opening quote
        // First pass: find the end and the length, so the value is built in
        // one allocation.
        let (mut j, mut len) = (self.i, 0usize);
        loop {
            let Some(&b) = self.s.get(j) else {
                return Err(Error::Unterminated);
            };
            j += 1;
            match b {
                b'"' => break,
                b'\\' => {
                    let Some(&c) = self.s.get(j) else {
                        return Err(Error::TrailingBackslash);
                    };
                    j += 1;
                    if (c < 0x20 && c != b'\t') || c == 0x7F {
                        return Err(Error::BadChar);
                    }
                    len += 1;
                }
                c if (c < 0x20 && c != b'\t') || c == 0x7F => return Err(Error::BadChar),
                _ => len += 1,
            }
            if len > self.lim.max_value {
                return Err(Error::TooLong("value"));
            }
        }
        let mut out: Vec<u8> = Vec::with_capacity(len);
        let mut k = self.i;
        while k < j - 1 {
            if self.s[k] == b'\\' {
                k += 1;
            }
            out.push(self.s[k]);
            k += 1;
        }
        self.i = j;
        // The input was a &str and a quote or backslash never splits a
        // character, so this is valid UTF-8.
        String::from_utf8(out).map_err(|_| Error::BadChar)
    }
    /// `name BWS = BWS (token / quoted-string)`.
    fn param(&mut self) -> Result<(String, String), Error> {
        let name = self.token("name", true)?;
        self.ows();
        if self.peek() != Some(b'=') {
            return Err(Error::Malformed("a parameter needs ="));
        }
        self.i += 1;
        self.ows();
        let value = match self.peek() {
            Some(b'"') => self.quoted()?,
            _ => self.token("value", false)?,
        };
        Ok((name, value))
    }

    fn list(&mut self, out: &mut Vec<Challenge>) -> Result<(), Error> {
        let mut cur_start = out.len();
        let mut started = false;
        loop {
            self.skip_list_gap();
            if self.eof() {
                return Ok(());
            }
            let save = self.i;
            let name = self.token("scheme", true)?;
            let spaced = matches!(self.peek(), Some(b' ' | b'\t'));
            self.ows();
            if self.peek() == Some(b'=') {
                // A parameter of the challenge before it.
                if !started {
                    return Err(Error::Malformed("a parameter before any scheme"));
                }
                if out[cur_start].token68.is_some() {
                    return Err(Error::Malformed("parameters after a token68"));
                }
                if out[cur_start].params.len() >= self.lim.max_params {
                    return Err(Error::TooMany("parameters"));
                }
                self.i = save;
                let (n, v) = self.param()?;
                let c = &mut out[cur_start];
                if c.params.iter().any(|(k, _)| *k == n) {
                    return Err(Error::DuplicateParam);
                }
                c.params.push((n, v));
                self.expect_sep()?;
                continue;
            }
            // A new challenge.
            if out.len() >= self.lim.max_challenges {
                return Err(Error::TooMany("challenges"));
            }
            cur_start = out.len();
            started = true;
            out.push(Challenge {
                scheme: name,
                token68: None,
                params: Vec::new(),
            });
            match self.peek() {
                None | Some(b',') => continue,
                Some(_) if spaced => {}
                Some(_) => return Err(Error::Malformed("a scheme is followed by a space")),
            }
            // token68 right after the scheme?
            let t = self.i;
            while matches!(self.peek(), Some(b) if is_t68(b)) {
                self.i += 1;
            }
            let run = self.i > t;
            while self.peek() == Some(b'=') {
                self.i += 1;
            }
            let end = self.i;
            self.ows();
            if run && (self.eof() || self.peek() == Some(b',')) {
                if end - t > self.lim.max_value {
                    return Err(Error::TooLong("token68"));
                }
                out[cur_start].token68 =
                    Some(String::from_utf8_lossy(&self.s[t..end]).into_owned());
                continue;
            }
            if self.lim.max_params == 0 {
                return Err(Error::TooMany("parameters"));
            }
            self.i = t;
            let (n, v) = self.param()?;
            let c = &mut out[cur_start];
            c.params.push((n, v));
            self.expect_sep()?;
        }
    }
}
