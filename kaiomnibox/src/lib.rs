//! What the address bar does with typed text: [`decide`].
//!
//! The rules, in order:
//!
//! 1. Leading and trailing spaces and control characters go. Nothing left is
//!    [`Refused::Empty`]; more than [`MAX_INPUT`] bytes is [`Refused::TooLong`],
//!    said before the text is read.
//! 2. A scheme at the front (`name:`, found the way the URL parser finds it,
//!    tabs and newlines inside ignored, any case) that is `javascript`, `data`,
//!    `file`, `view-source` or another script-bearing or local one is
//!    [`Refused::Blocked`], whatever follows. `http` and `https` are parsed as
//!    typed, and kept. A name with `//` after it, or `ftp`, `ws`, `wss`, `mailto`,
//!    `tel`, is [`Refused::Unsupported`]. `localhost:8080` and `example.com:80`
//!    are a host and a port, not a scheme.
//! 3. Otherwise: a leading `?` is a search for what follows; any space or
//!    control character inside is a search; an `@` before the first `/`, `?` or
//!    `#` is a search (a bare `user@host` is not a URL: userinfo is shown only
//!    when typed as `scheme://user@host`); `localhost`, an IPv4 or bracketed
//!    IPv6 literal, or `name.tld` (a dot, plain labels, a last label of two or
//!    more characters that is not all digits), each with an optional `:port`
//!    and a path, query or fragment, is `https://` and what was typed; anything
//!    else is a search.
//!
//! A search is the caller's template with its one `%s` replaced by the query,
//! percent-encoded (every byte but the unreserved ones), so the engine is a
//! setting and the query can never be anything but one value of it.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

use alloc::string::String;
use weburl::Url;
use weburl::percent::{Set, encode_str};

/// The longest text read.
pub const MAX_INPUT: usize = 32 * 1024;
/// The longest search template.
pub const MAX_TEMPLATE: usize = 2048;

/// What to do with the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Go to this URL. `guessed_scheme` is set when `https://` was added: the
    /// caller may fall back to `http` for what is not on https.
    Navigate { url: Url, guessed_scheme: bool },
    /// Search: go to this URL, built from the template.
    Search(Url),
}

/// Why the text is not acted on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Nothing typed, or no query after a `?`.
    Empty,
    /// Over [`MAX_INPUT`].
    TooLong,
    /// A scheme that must never be navigated from the bar.
    Blocked,
    /// A scheme the bar does not open.
    Unsupported,
    /// Typed as a URL, and not one.
    Invalid(weburl::Error),
}

/// Why a template is not one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadTemplate {
    /// Over [`MAX_TEMPLATE`].
    TooLong,
    /// No `%s`, or more than one.
    Placeholder,
    /// Not an `http` or `https` URL with a host.
    NotHttp,
    /// The `%s` is in the host, or in the fragment: the query could change
    /// where the search goes.
    Placement,
    /// It does not parse once a query is in it.
    Invalid,
}

/// A search engine's URL with `%s` where the query goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchTemplate {
    before: String,
    after: String,
}

impl SearchTemplate {
    /// Checks a template: at most [`MAX_TEMPLATE`] bytes, an `http` or `https`
    /// URL, exactly one `%s`, and that in the path or the query.
    pub fn new(template: &str) -> Result<Self, BadTemplate> {
        if template.len() > MAX_TEMPLATE {
            return Err(BadTemplate::TooLong);
        }
        if template.matches("%s").count() != 1 {
            return Err(BadTemplate::Placeholder);
        }
        let at = template.find("%s").unwrap_or(0);
        let rest = ["https://", "http://"]
            .iter()
            .find_map(|p| {
                template
                    .get(..p.len())
                    .filter(|h| h.eq_ignore_ascii_case(p))
            })
            .map(str::len)
            .ok_or(BadTemplate::NotHttp)?;
        let host_end = template[rest..]
            .find(['/', '?', '#'])
            .map_or(template.len(), |i| rest + i);
        let fragment = template.find('#').unwrap_or(template.len());
        // The query must come after the host's own `/`, `?` or `#`, never touch it.
        if at <= host_end || at > fragment {
            return Err(BadTemplate::Placement);
        }
        let t = SearchTemplate {
            before: template[..at].into(),
            after: template[at + 2..].into(),
        };
        // It must parse with a query in it, and keep its host.
        let probe = t.build("x").map_err(|_| BadTemplate::Invalid)?;
        let own = Url::parse(&alloc::format!("{}{}", &template[..host_end], "/"))
            .map_err(|_| BadTemplate::Invalid)?;
        if probe.host_parsed() != own.host_parsed() || probe.scheme() != own.scheme() {
            return Err(BadTemplate::Invalid);
        }
        Ok(t)
    }

    fn build(&self, query: &str) -> Result<Url, weburl::Error> {
        let mut s = String::with_capacity(self.before.len() + query.len() * 3 + self.after.len());
        s.push_str(&self.before);
        encode_str(query, Set::Component, &mut s);
        s.push_str(&self.after);
        Url::parse(&s)
    }
}

/// Schemes that run script, read local data or wrap other content: never
/// navigated from the bar.
fn blocked(s: &str) -> bool {
    matches!(
        s,
        "javascript"
            | "data"
            | "file"
            | "view-source"
            | "vbscript"
            | "blob"
            | "filesystem"
            | "about"
    )
}

/// Schemes that are not the web's, and not opened here.
fn unsupported(s: &str) -> bool {
    matches!(s, "ftp" | "ws" | "wss" | "mailto" | "tel" | "sms")
}

const SCHEME_MAX: usize = 16;

/// The scheme at the front of `s`, the way the URL parser finds it: tabs and
/// newlines are skipped, case is folded; `None` when it is not one or is longer
/// than any name here (so cannot be one). Returns it and the rest after `:`.
fn scheme(s: &str) -> Option<([u8; SCHEME_MAX], usize, &str)> {
    let mut buf = [0u8; SCHEME_MAX];
    let mut n = 0;
    let mut over = false;
    for (i, c) in s.char_indices() {
        if matches!(c, '\t' | '\n' | '\r') {
            continue;
        }
        if c == ':' {
            return (n > 0).then(|| (buf, if over { SCHEME_MAX + 1 } else { n }, &s[i + 1..]));
        }
        let ok = if n == 0 && !over {
            c.is_ascii_alphabetic()
        } else {
            c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')
        };
        if !ok {
            return None;
        }
        if n < SCHEME_MAX {
            buf[n] = c.to_ascii_lowercase() as u8;
            n += 1;
        } else {
            over = true;
        }
    }
    None
}

/// `rest` (after a `name:`) is a port, then nothing or a path, query, fragment.
fn is_port_then_path(rest: &str) -> bool {
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0 && (digits == rest.len() || rest[digits..].starts_with(['/', '?', '#']))
}

fn is_ipv4_shape(host: &str) -> bool {
    let mut parts = 0;
    host.split('.').all(|p| {
        parts += 1;
        !p.is_empty() && p.len() <= 3 && p.bytes().all(|b| b.is_ascii_digit())
    }) && parts == 4
}

fn is_domain_shape(host: &str) -> bool {
    let mut labels = 0;
    let mut last = "";
    let plain = host.split('.').all(|l| {
        labels += 1;
        last = l;
        !l.is_empty()
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.chars().all(|c| c.is_alphanumeric() || c == '-')
    });
    plain && labels >= 2 && last.chars().count() >= 2 && !last.bytes().all(|b| b.is_ascii_digit())
}

/// Whether `authority` (up to the first `/`, `?` or `#`) is a host that is
/// typed as a bare URL.
fn is_host_like(authority: &str) -> bool {
    let (host, port) = if authority.starts_with('[') {
        match authority.find(']') {
            Some(i) => (&authority[..=i], &authority[i + 1..]),
            None => return false,
        }
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => (h, &authority[h.len()..=h.len() + p.len()]),
            None => (authority, ""),
        }
    };
    let port_ok = port.is_empty()
        || (port.starts_with(':')
            && port.len() > 1
            && port[1..].bytes().all(|b| b.is_ascii_digit()));
    if !port_ok {
        return false;
    }
    host.starts_with('[')
        || host.eq_ignore_ascii_case("localhost")
        || is_ipv4_shape(host)
        || is_domain_shape(host)
}

fn search(query: &str, template: &SearchTemplate) -> Result<Decision, Refused> {
    let q = query.trim_matches(|c: char| c <= ' ');
    if q.is_empty() {
        return Err(Refused::Empty);
    }
    template
        .build(q)
        .map(Decision::Search)
        .map_err(Refused::Invalid)
}

/// Decides what `typed` is. See the module's rules.
pub fn decide(typed: &str, template: &SearchTemplate) -> Result<Decision, Refused> {
    if typed.len() > MAX_INPUT {
        return Err(Refused::TooLong);
    }
    let text = typed.trim_matches(|c: char| c <= ' ');
    if text.is_empty() {
        return Err(Refused::Empty);
    }
    if let Some((name, n, rest)) = scheme(text) {
        let name = if n <= SCHEME_MAX {
            core::str::from_utf8(&name[..n]).unwrap_or("")
        } else {
            ""
        };
        if blocked(name) {
            return Err(Refused::Blocked);
        }
        let plain: Option<String> = matches!(name, "http" | "https").then(|| {
            // The URL parser drops tabs and newlines; so does the text it is given.
            text.chars()
                .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
                .collect()
        });
        if let Some(clean) = plain {
            return Url::parse(&clean)
                .map(|url| Decision::Navigate {
                    url,
                    guessed_scheme: false,
                })
                .map_err(Refused::Invalid);
        }
        let host_and_port = is_port_then_path(rest);
        if !host_and_port && (unsupported(name) || rest.starts_with("//")) {
            return Err(Refused::Unsupported);
        }
    }
    if let Some(q) = text.strip_prefix('?') {
        return search(q, template);
    }
    if text.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return search(text, template);
    }
    let end = text.find(['/', '?', '#']).unwrap_or(text.len());
    let authority = &text[..end];
    if authority.contains('@') || !is_host_like(authority) {
        return search(text, template);
    }
    let mut full = String::with_capacity(8 + text.len());
    full.push_str("https://");
    full.push_str(text);
    Url::parse(&full)
        .map(|url| Decision::Navigate {
            url,
            guessed_scheme: true,
        })
        .map_err(Refused::Invalid)
}
