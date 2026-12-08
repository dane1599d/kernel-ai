//! MIME type records.

use crate::{Error, Limits};
use alloc::string::String;
use alloc::vec::Vec;

/// A parameter: a lower-case name and a value of bytes (0x09, 0x20 to 0x7E
/// and 0x80 to 0xFF).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Param {
    pub name: String,
    pub value: Vec<u8>,
}

/// A parsed MIME type; type and subtype are lower case.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mime {
    type_: String,
    subtype: String,
    params: Vec<Param>,
    /// Parameters that were not kept: malformed, a name already seen, or
    /// past `Limits::max_params`.
    pub dropped: usize,
    /// The value was longer than `Limits::max_mime`, so only that much was
    /// read (the last parameter may be cut).
    pub truncated: bool,
}

fn is_ws(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | b'\r' | b' ')
}

fn is_token(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'^'
                | b'_'
                | b'`'
                | b'|'
                | b'~'
        )
}

fn is_quoted_ok(b: u8) -> bool {
    b == b'\t' || (0x20..=0x7e).contains(&b) || b >= 0x80
}

fn trim_end(mut b: &[u8]) -> &[u8] {
    while let [r @ .., l] = b {
        if is_ws(*l) {
            b = r
        } else {
            break;
        }
    }
    b
}

fn trim(mut b: &[u8]) -> &[u8] {
    while let [f, r @ ..] = b {
        if is_ws(*f) {
            b = r
        } else {
            break;
        }
    }
    trim_end(b)
}

fn all_token(b: &[u8]) -> bool {
    !b.is_empty() && b.iter().all(|&c| is_token(c))
}

/// ASCII, so this cannot fail.
fn ascii_lower(b: &[u8]) -> String {
    b.iter().map(|c| c.to_ascii_lowercase() as char).collect()
}

impl Mime {
    /// Parses a `Content-Type` value. Our own ceilings do not make it fail
    /// where the standard would not: a value past `max_mime` is read as far
    /// as that (`truncated`), and parameters past `max_params` are counted in
    /// `dropped`. The cut is read when a `;` after the `/` lies inside it, or
    /// when the first byte past it that is not white space is a `;` or there
    /// is none; otherwise the subtype of the whole value runs past the cut (it
    /// would hold white space and more) and the value is `TooLong`, so a
    /// caller can tell that apart from a type that is malformed.
    pub fn parse(input: &[u8], l: &Limits) -> Result<Mime, Error> {
        let mut start = 0;
        while start < input.len() && is_ws(input[start]) {
            start += 1;
        }
        let input = &input[start..];
        if input.len() > l.max_mime {
            let cut = &input[..l.max_mime];
            // The cut is read if a `;` after the `/` ends the subtype inside
            // it, or if what follows the cut is white space and then a `;`
            // or nothing (the subtype is then whole, with white space the
            // standard trims). Otherwise the subtype of the whole value runs
            // past the cut: `text/html`, 5000 spaces and `x` is not a type,
            // and reading the cut would call it `text/html`.
            let after = cut.iter().position(|&c| c == b'/').map_or(0, |i| i + 1);
            let next = input[l.max_mime..].iter().find(|&&c| !is_ws(c));
            if !cut[after..].contains(&b';') && next.is_some_and(|&c| c != b';') {
                return Err(Error::TooLong);
            }
            let mut m = Mime::parse_in(cut, l).map_err(|_| Error::TooLong)?;
            m.truncated = true;
            return Ok(m);
        }
        Mime::parse_in(input, l)
    }

    fn parse_in(input: &[u8], l: &Limits) -> Result<Mime, Error> {
        let b = trim(input);
        if b.is_empty() {
            return Err(Error::Empty);
        }
        let slash = b.iter().position(|&c| c == b'/').ok_or(Error::NoSlash)?;
        if !all_token(&b[..slash]) {
            return Err(Error::BadType);
        }
        let rest = &b[slash + 1..];
        let sub_end = rest.iter().position(|&c| c == b';').unwrap_or(rest.len());
        let sub = trim_end(&rest[..sub_end]);
        if !all_token(sub) {
            return Err(Error::BadSubtype);
        }
        let mut m = Mime {
            type_: ascii_lower(&b[..slash]),
            subtype: ascii_lower(sub),
            params: Vec::new(),
            dropped: 0,
            truncated: false,
        };
        // `p` is at a `;` or at the end.
        let mut p = sub_end;
        while p < rest.len() {
            p += 1;
            while p < rest.len() && is_ws(rest[p]) {
                p += 1;
            }
            let ns = p;
            while p < rest.len() && rest[p] != b';' && rest[p] != b'=' {
                p += 1;
            }
            let name = &rest[ns..p];
            if p >= rest.len() || rest[p] == b';' {
                // A name with no value; nothing at all is not a parameter.
                m.dropped += usize::from(!name.is_empty());
                continue;
            }
            p += 1; // the `=`
            // A bad name, or one already kept, costs no copy of its value.
            let want = all_token(name)
                && !m
                    .params
                    .iter()
                    .any(|q| q.name.as_bytes().eq_ignore_ascii_case(name));
            let mut value = Vec::new();
            if p < rest.len() && rest[p] == b'"' {
                p += 1;
                loop {
                    while p < rest.len() && rest[p] != b'"' && rest[p] != b'\\' {
                        if want {
                            value.push(rest[p]);
                        }
                        p += 1;
                    }
                    if p >= rest.len() {
                        break;
                    }
                    let q = rest[p];
                    p += 1;
                    if q == b'\\' {
                        if p >= rest.len() {
                            if want {
                                value.push(b'\\');
                            }
                            break;
                        }
                        if want {
                            value.push(rest[p]);
                        }
                        p += 1;
                    } else {
                        break;
                    }
                }
                // Whatever follows the closing quote, up to the next `;`.
                while p < rest.len() && rest[p] != b';' {
                    p += 1;
                }
            } else {
                let vs = p;
                while p < rest.len() && rest[p] != b';' {
                    p += 1;
                }
                let v = trim_end(&rest[vs..p]);
                if v.is_empty() {
                    m.dropped += 1;
                    continue;
                }
                if want {
                    value.extend_from_slice(v);
                }
            }
            if !want || !value.iter().all(|&c| is_quoted_ok(c)) {
                m.dropped += 1;
                continue;
            }
            let name = ascii_lower(name);
            if m.params.len() >= l.max_params {
                m.dropped += 1;
                continue;
            }
            m.params.push(Param { name, value });
        }
        Ok(m)
    }

    pub fn type_(&self) -> &str {
        &self.type_
    }

    pub fn subtype(&self) -> &str {
        &self.subtype
    }

    /// `type/subtype`.
    pub fn essence(&self) -> String {
        let mut s = String::with_capacity(self.type_.len() + 1 + self.subtype.len());
        s.push_str(&self.type_);
        s.push('/');
        s.push_str(&self.subtype);
        s
    }

    pub fn params(&self) -> &[Param] {
        &self.params
    }

    /// A parameter's value; `name` in lower case.
    pub fn param(&self, name: &str) -> Option<&[u8]> {
        self.params
            .iter()
            .find(|p| p.name == name)
            .map(|p| p.value.as_slice())
    }

    pub fn is_image(&self) -> bool {
        self.type_ == "image"
    }

    pub fn is_audio_or_video(&self) -> bool {
        self.type_ == "audio" || self.type_ == "video" || self.essence_is("application/ogg")
    }

    /// `text/html`.
    pub fn is_html(&self) -> bool {
        self.essence_is("text/html")
    }

    /// `text/xml`, `application/xml`, or any `+xml` subtype.
    pub fn is_xml(&self) -> bool {
        self.essence_is("text/xml")
            || self.essence_is("application/xml")
            || self.subtype.ends_with("+xml")
    }

    pub(crate) fn essence_is(&self, e: &str) -> bool {
        e.split_once('/')
            .is_some_and(|(t, s)| t == self.type_ && s == self.subtype)
    }

    /// `essence;name=value...`, a value in quotes when it is empty or has a
    /// byte that is not a token byte (with `"` and `\` escaped).
    pub fn serialize(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(self.type_.as_bytes());
        out.push(b'/');
        out.extend_from_slice(self.subtype.as_bytes());
        for p in &self.params {
            out.push(b';');
            out.extend_from_slice(p.name.as_bytes());
            out.push(b'=');
            if all_token(&p.value) {
                out.extend_from_slice(&p.value);
            } else {
                out.push(b'"');
                for &c in &p.value {
                    if c == b'"' || c == b'\\' {
                        out.push(b'\\');
                    }
                    out.push(c);
                }
                out.push(b'"');
            }
        }
        out
    }
}
