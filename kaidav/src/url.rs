//! The server's origin and the hrefs it answers with. A server may say
//! anything in an `href`; one that leaves the origin it was asked, or changes
//! the scheme, is refused here and nowhere else, so every path this crate
//! hands back is on the origin the caller trusts.

use crate::Error;
use alloc::string::String;
use alloc::vec::Vec;

/// Why an href (or a base URL) was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// Empty, too long, or a character a URI may not have (space, control,
    /// non-ASCII, backslash, quotes, angle brackets), or a bad `%` escape.
    BadChar,
    /// `%00`, `%0A` or `%0D`: an escape for a character that splits lines.
    BadEscape,
    /// A fragment (`#`): a server does not name one.
    Fragment,
    /// A scheme other than the base's (`http` for `https` is a downgrade).
    Scheme,
    /// Another host or port, a network-path reference to one, or user info.
    Origin,
    /// `..` past the root.
    EscapesRoot,
    /// The base URL itself is not `http(s)://host[:port]/path`.
    BadBase,
}

/// The URL requests go to: scheme, authority and path of the collection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Base {
    scheme: String,
    /// Lowercase host, `:port` only when not the scheme's default.
    authority: String,
    path: String,
}

fn is_unreserved_or_sub(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'-' | b'.'
                | b'_'
                | b'~'
                | b'!'
                | b'$'
                | b'&'
                | b'\''
                | b'('
                | b')'
                | b'*'
                | b'+'
                | b','
                | b';'
                | b'='
                | b':'
                | b'@'
                | b'/'
                | b'?'
                | b'%'
                | b'['
                | b']'
        )
}

fn hex(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

/// Every character a URI reference may have, every `%` followed by two hex
/// digits, none of them a NUL or a line end.
fn check_chars(s: &str) -> Result<(), Fault> {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                let (Some(h), Some(l)) = (
                    b.get(i + 1).and_then(|c| hex(*c)),
                    b.get(i + 2).and_then(|c| hex(*c)),
                ) else {
                    return Err(Fault::BadChar);
                };
                if matches!(h * 16 + l, 0 | 0x0A | 0x0D) {
                    return Err(Fault::BadEscape);
                }
                i += 3;
            }
            b'#' => return Err(Fault::Fragment),
            c if is_unreserved_or_sub(c) => i += 1,
            _ => return Err(Fault::BadChar),
        }
    }
    Ok(())
}

/// `scheme:` at the start of a reference (before any `/`, `?` or `#`).
fn scheme_of(s: &str) -> Option<&str> {
    let end = s.find([':', '/', '?', '#'])?;
    let head = &s[..end];
    let ok = s.as_bytes()[end] == b':'
        && head.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && head
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    ok.then_some(head)
}

/// `host[:port]` of an authority, in the form `Base` keeps: lowercase, and no
/// port when it is the scheme's own.
fn authority(raw: &str, scheme: &str) -> Result<String, Fault> {
    if raw.contains('@') {
        return Err(Fault::Origin);
    }
    let (host, port) = if raw.starts_with('[') {
        let end = raw.find(']').ok_or(Fault::BadBase)?;
        let port = match &raw[end + 1..] {
            "" => None,
            p => Some(p.strip_prefix(':').ok_or(Fault::BadBase)?),
        };
        (&raw[..=end], port)
    } else {
        match raw.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (raw, None),
        }
    };
    let host_ok = !host.is_empty()
        && host.len() <= 255
        && host.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'[' | b']' | b':')
        });
    if !host_ok {
        return Err(Fault::BadBase);
    }
    let mut out = host.to_ascii_lowercase();
    if let Some(p) = port {
        let n: u16 = match p {
            "" => return Err(Fault::BadBase),
            p if p.bytes().all(|b| b.is_ascii_digit()) => p.parse().map_err(|_| Fault::BadBase)?,
            _ => return Err(Fault::BadBase),
        };
        let default = if scheme == "https" { 443 } else { 80 };
        if n != default {
            out.push(':');
            out.push_str(&alloc::format!("{n}"));
        }
    }
    Ok(out)
}

fn split_origin(s: &str) -> Result<(&str, &str), Fault> {
    // `//host/path` -> (`host`, `/path`)
    let rest = s.strip_prefix("//").ok_or(Fault::BadBase)?;
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    Ok((&rest[..end], &rest[end..]))
}

/// 1 for a segment that is `.`, 2 for `..` (either may spell its dots `%2e`),
/// else 0.
fn dot_count(seg: &str) -> u8 {
    let mut n = 0;
    let mut b = seg.as_bytes();
    while !b.is_empty() {
        if b[0] == b'.' {
            n += 1;
            b = &b[1..];
        } else if b.len() >= 3 && b[0] == b'%' && b[1] == b'2' && (b[2] | 0x20) == b'e' {
            n += 1;
            b = &b[3..];
        } else {
            return 0;
        }
    }
    n
}

/// Remove `.` and `..` segments (also as `%2e`); `..` past the root is refused.
fn dots_raw(path: &str) -> Result<String, Fault> {
    let (path, query) = match path.find('?') {
        Some(i) => path.split_at(i),
        None => (path, ""),
    };
    if !path.split('/').any(|seg| dot_count(seg) > 0) {
        return Ok(alloc::format!("{path}{query}"));
    }
    let mut out: Vec<&str> = Vec::new();
    let mut trailing = false;
    for seg in path.split('/').skip(1) {
        trailing = false;
        match dot_count(seg) {
            1 => trailing = true,
            2 => {
                out.pop().ok_or(Fault::EscapesRoot)?;
                trailing = true;
            }
            _ => out.push(seg),
        }
    }
    let mut s = String::from("/");
    s.push_str(&out.join("/"));
    if trailing && !out.is_empty() {
        s.push('/');
    }
    s.push_str(query);
    Ok(s)
}

/// A byte a path segment may hold as itself and that means nothing in one
/// (RFC 3986 unreserved, `:` and `@`): in a path its escape is written as
/// the byte, so `%40` and `@` are one path.
fn plain_in_path(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b':' | b'@')
}

/// The byte the escape at `s[i..]` (`%XX`) stands for, if well formed.
fn escaped(s: &[u8], i: usize) -> Option<u8> {
    let (h, l) = (hex(*s.get(i + 1)?)?, hex(*s.get(i + 2)?)?);
    Some(h * 16 + l)
}

/// Whether every escape in `s` is as `dots` writes it: upper-case hex, and
/// none for a byte [`plain_in_path`] before the query.
fn escapes_normal(s: &str) -> bool {
    let query = s.find('?').unwrap_or(s.len());
    let b = s.as_bytes();
    (0..b.len()).filter(|&i| b[i] == b'%').all(|i| {
        let upper = !b[i + 1..b.len().min(i + 3)]
            .iter()
            .any(u8::is_ascii_lowercase);
        upper && !(i < query && escaped(b, i).is_some_and(plain_in_path))
    })
}

/// `dots_raw`, then a path that is a path: one that starts with `//` (as
/// `/.//host/x` or `/a/..//host/x` do once the dots are gone) reads as a
/// network-path reference to another host, so it is refused. The escapes
/// stay as written: this is the server's own spelling ([`Base::spelled`]).
fn dots_spelled(path: &str) -> Result<String, Fault> {
    let s = dots_raw(path)?;
    if s.starts_with("//") {
        return Err(Fault::Origin);
    }
    Ok(s)
}

/// `s` with its escapes written one way, if they are not already: upper-case
/// hex (`%2f`, `%2F` are one path), and in the path (not the query) one for a
/// byte [`plain_in_path`] written as the byte (`%40`, `@` are one path).
fn respelled(s: &str) -> Option<String> {
    if escapes_normal(s) {
        return None;
    }
    let query = s.find('?').unwrap_or(s.len());
    let mut out = String::with_capacity(s.len());
    let mut keep = 0;
    for (i, c) in s.char_indices() {
        if c == '%' {
            out.push_str(&s[keep..i]);
            let hex = s.get(i + 1..i + 3).unwrap_or("");
            match escaped(s.as_bytes(), i) {
                Some(b) if i < query && plain_in_path(b) => out.push(char::from(b)),
                _ => {
                    out.push('%');
                    out.push_str(&hex.to_ascii_uppercase());
                }
            }
            keep = i + 1 + hex.len();
        }
    }
    out.push_str(&s[keep..]);
    Some(out)
}

/// `dots_spelled`, then the escapes as `respelled` writes them.
fn dots(path: &str) -> Result<String, Fault> {
    let s = dots_spelled(path)?;
    Ok(respelled(&s).unwrap_or(s))
}

/// Absolute, URI characters only, no `.` or `..` segment, not `//` first.
fn is_dotless_path(path: &str) -> bool {
    let p = path.split('?').next().unwrap_or("");
    path.starts_with('/')
        && !path.starts_with("//")
        && check_chars(path).is_ok()
        && !p.split('/').any(|seg| matches!(dot_count(seg), 1 | 2))
}

/// Whether `path` is written as [`Base::resolve`] writes a path (so `dots`
/// would leave it as it is): absolute, URI characters only, no `.` or `..`
/// segment, not `//` first, and escapes as `dots` writes them. Allocates
/// nothing.
pub(crate) fn is_normal_path(path: &str) -> bool {
    is_dotless_path(path) && escapes_normal(path)
}

/// Whether `spelled` is a spelling of the normal path `normal`, as
/// [`Base::spelled`] writes one: absolute, URI characters only, no `.` or
/// `..` segment, not `//` first, and `normal` once its escapes are written
/// as [`Base::resolve`] writes them.
pub(crate) fn spells(spelled: &str, normal: &str) -> bool {
    is_dotless_path(spelled) && respelled(spelled).as_deref().unwrap_or(spelled) == normal
}

/// The bytes `s` stands for, every escape decoded: `a+b` and `a%2Bb` are the
/// same bytes, though not the same path in the normal form.
pub(crate) fn decoded(s: &str) -> impl Iterator<Item = u8> + '_ {
    let b = s.as_bytes();
    let mut i = 0;
    core::iter::from_fn(move || {
        let c = *b.get(i)?;
        let v = if c == b'%' { escaped(b, i) } else { None };
        i += if v.is_some() { 3 } else { 1 };
        Some(v.unwrap_or(c))
    })
}

impl Base {
    /// `http://host[:port]/path` or `https://...`: no user info, no fragment.
    pub fn parse(url: &str) -> Result<Base, Error> {
        Self::parse_inner(url).map_err(Error::Href)
    }

    fn parse_inner(url: &str) -> Result<Base, Fault> {
        check_chars(url).map_err(|f| {
            if f == Fault::BadChar {
                Fault::BadBase
            } else {
                f
            }
        })?;
        let scheme = scheme_of(url).ok_or(Fault::BadBase)?.to_ascii_lowercase();
        if !matches!(scheme.as_str(), "http" | "https") {
            return Err(Fault::Scheme);
        }
        let (raw, path) = split_origin(&url[scheme.len() + 1..])?;
        let authority = authority(raw, &scheme)?;
        let path = if path.is_empty() || path.starts_with('?') {
            alloc::format!("/{path}")
        } else {
            String::from(path)
        };
        Ok(Base {
            scheme,
            authority,
            path: dots(&path)?,
        })
    }

    pub fn scheme(&self) -> &str {
        &self.scheme
    }

    /// `host` or `host:port`, for the `Host` header.
    pub fn authority(&self) -> &str {
        &self.authority
    }

    /// The path (and query) requests go to.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The full URL of `path`, which `resolve` returned.
    pub fn url(&self, path: &str) -> String {
        alloc::format!("{}://{}{}", self.scheme, self.authority, path)
    }

    /// An absolute `https` URL on another origin, as `https://host[:port]/path`
    /// (the form [`Base::parse`] takes): for a principal or home set that lives
    /// on another host, as iCloud's do. No user info, no fragment, the same
    /// character rules as any href; the caller decides whether to follow it.
    pub fn external(href: &str, max: usize) -> Result<String, Error> {
        if href.len() > max {
            return Err(Error::TooLong { what: "href", max });
        }
        Self::external_inner(href).map_err(Error::Href)
    }

    fn external_inner(href: &str) -> Result<String, Fault> {
        check_chars(href)?;
        let scheme = scheme_of(href).ok_or(Fault::Origin)?;
        if !scheme.eq_ignore_ascii_case("https") {
            return Err(Fault::Scheme);
        }
        let (raw, path) = split_origin(&href[scheme.len() + 1..]).map_err(|_| Fault::Origin)?;
        let authority = authority(raw, "https").map_err(|_| Fault::Origin)?;
        let path = if path.is_empty() || path.starts_with('?') {
            alloc::format!("/{path}")
        } else {
            String::from(path)
        };
        Ok(alloc::format!("https://{authority}{}", dots(&path)?))
    }

    /// This origin with `path`, which `resolve` returned.
    pub(crate) fn with_path(&self, path: String) -> Base {
        Base {
            scheme: self.scheme.clone(),
            authority: self.authority.clone(),
            path,
        }
    }

    /// The same origin with another path.
    pub fn at(&self, path: &str) -> Result<Base, Error> {
        Ok(Base {
            scheme: self.scheme.clone(),
            authority: self.authority.clone(),
            path: self.resolve(path, usize::MAX)?,
        })
    }

    /// Where `href` points, as a path (and query) on this origin. An absolute
    /// URL must be this scheme and authority; a `//host` reference must be
    /// this authority; a path or relative reference is resolved against the
    /// base's path. `max` is the longest href accepted.
    ///
    /// The path is in its normal form, the one to compare: escapes in upper
    /// case, and in the path one for a letter, digit, `-._~`, `:` or `@` is
    /// written as the character. Decoding `%40` and `%3A` goes past RFC 3986
    /// section 6.2.2 (`@` and `:` are delimiters there): it is the
    /// protocol-based normalisation of section 6.2.4, which holds on a server
    /// that decodes a path before it looks it up, as every one checked does.
    /// A request sends the server's own spelling instead ([`Base::spelled`]).
    pub fn resolve(&self, href: &str, max: usize) -> Result<String, Error> {
        self.resolve_both(href, max).map(|(normal, _)| normal)
    }

    /// Where `href` points, as [`Base::resolve`] says, with its escapes as
    /// written (the dot segments still go): the server's own spelling, to send
    /// back to it. A server that keys by the bytes of a path, not what they
    /// decode to, knows a member only by those.
    pub fn spelled(&self, href: &str, max: usize) -> Result<String, Error> {
        if href.len() > max {
            return Err(Error::TooLong { what: "href", max });
        }
        self.locate(href).map_err(Error::Href)
    }

    /// [`Base::resolve`], and [`Base::spelled`] when it is not the same.
    pub(crate) fn resolve_both(
        &self,
        href: &str,
        max: usize,
    ) -> Result<(String, Option<String>), Error> {
        let spelled = self.spelled(href, max)?;
        Ok(match respelled(&spelled) {
            Some(normal) => (normal, Some(spelled)),
            None => (spelled, None),
        })
    }

    fn locate(&self, href: &str) -> Result<String, Fault> {
        if href.is_empty() {
            return Err(Fault::BadChar);
        }
        check_chars(href)?;
        let rest = if let Some(scheme) = scheme_of(href) {
            if !scheme.eq_ignore_ascii_case(&self.scheme) {
                return Err(Fault::Scheme);
            }
            &href[scheme.len() + 1..]
        } else {
            href
        };
        if rest.starts_with("//") {
            let (raw, path) = split_origin(rest)?;
            if authority(raw, &self.scheme).map_err(|_| Fault::Origin)? != self.authority {
                return Err(Fault::Origin);
            }
            let path = if path.is_empty() || path.starts_with('?') {
                alloc::format!("/{path}")
            } else {
                String::from(path)
            };
            return dots_spelled(&path);
        }
        if scheme_of(href).is_some() {
            // `https:foo`: a scheme and no authority.
            return Err(Fault::Origin);
        }
        if rest.starts_with('/') {
            return dots_spelled(rest);
        }
        let merged = if rest.starts_with('?') {
            let base = self.path.split('?').next().unwrap_or("/");
            alloc::format!("{base}{rest}")
        } else {
            let base = self.path.split('?').next().unwrap_or("/");
            let dir = &base[..base.rfind('/').map_or(0, |i| i + 1)];
            alloc::format!("{dir}{rest}")
        };
        dots_spelled(&merged)
    }
}
