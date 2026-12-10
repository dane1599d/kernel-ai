//! What the address bar does with typed text: [`decide`].
//!
//! The rules, in order:
//!
//! 1. White space, control characters up to space, and the invisible format
//!    characters that pasted text carries (U+00AD, U+061C, U+180E,
//!    U+200B-U+200F, U+202A-U+202E, U+2060-U+2064, U+2066-U+2069 and U+FEFF)
//!    go from both ends. Nothing left is [`Refused::Empty`]; more than
//!    [`MAX_INPUT`] bytes is [`Refused::TooLong`], said before the text is read.
//! 2. A local path is [`Refused::Blocked`], spaces and all: it is the `file:`
//!    case typed without its scheme, and its folder and file names are not the
//!    search engine's. A path is one or more `/` then a name (a letter, digit,
//!    `.`, `_`, `-`, `~` or `$`); `~/` or `~user/`; `./` or `../`, then a name
//!    after any more `/`; a drive letter then `:\` or `:/`; `\\` (UNC, `\\?\`
//!    and `\\.\` too); `\` then a name then `\` with no space right before it
//!    (`\Users\alice\…`, `\Program Files\…`); or an environment variable,
//!    `%NAME%`, `${NAME}`, or `$NAME` for HOME, USERPROFILE, APPDATA,
//!    LOCALAPPDATA, TEMP, TMP, TMPDIR, PWD or XDG_… in any case, then `/` or
//!    `\`. `c:foo` is not one, and neither is a lone `/`, `/` then a space,
//!    `~alice`, `$HOME`, `./ vs ../` or `\frac{1}{2}`: no folder's name
//!    follows, so nothing private is sent, and they go on to be searched. Nor
//!    are `\alpha \beta` and `\n vs \r\n` (LaTeX and escapes) or `$BTC/USD`
//!    (cashtags), searched far more often than typed as paths.
//! 3. A scheme at the front (`name:`, found the way the URL parser finds it,
//!    tabs and newlines inside ignored, any case) that is `javascript`, `data`,
//!    `file`, `view-source` or another script-bearing or local one is
//!    [`Refused::Blocked`], whatever follows. `http` and `https` are parsed as
//!    typed, and kept. A name with `//` after it, or `ftp`, `ws`, `wss`,
//!    `mailto`, `tel` or `sms`, is [`Refused::Unsupported`], unless a port
//!    follows the `:` (digits, then nothing or a `/`, `?` or `#`): that is a
//!    host and a port, not a scheme, and goes on to rule 4 (`localhost:8080`,
//!    `example.com:80` and `devbox:8080` open; `tel:5060` is searched, as a
//!    scheme's name is not a host's).
//! 4. Otherwise: a leading `?` is a search for what follows, whatever it is.
//!    A password (below) is [`Refused::Credentials`], unless a host the bar
//!    opens by its name comes first and nothing inside is white space or a
//!    control character: then the `@` is in that host's path
//!    (`example.com:8080/x:y@z.test` opens `example.com`). A one-label host is
//!    not such a name, as it may be the password's user
//!    (`admin:1234/abc@router.lan`), so one with an `@` then a host's shape in
//!    its path is refused too: `devbox:8080/@me` and `verdaccio:4873/@acme/ui`
//!    (typed with `https://`, they open). Any white space or control
//!    character inside is a search. `localhost`, an IPv4 or bracketed IPv6
//!    literal, or `name.tld` (a dot, plain labels, a last label of two or
//!    more characters that is not all digits), each with an optional `:port`,
//!    or one plain ASCII label with a port (`devbox:8080`: see below), each
//!    then a path, query or fragment, is `https://` and what was typed.
//!    Anything else is a search, an `@` before the first `/`, `?` or `#`
//!    included (a bare `user@host` is not a URL: userinfo is shown only when
//!    typed as `scheme://user@host`).
//!
//! A password is `user:password@host`. The user is the text before the first
//! `:`, with no white space in it (`how to log in: admin@router` is a
//! sentence). The password does not start with white space (`RE: lunch@noon`)
//! and may hold anything after that: spaces, `@`, `/`, `?` and `#`. The host
//! follows any `@` after that `:` with no white space right before it (an `@`
//! after a space starts a handle: `site:twitter.com @nasa` and
//! `Subject:Hello @team` are searched, and so is a password that ends in a
//! space), up to a `/`, `?`, `#`, `@`, `\`, white space, control or invisible
//! (rule 1) character, and need not be one the bar would open: one it opens;
//! any `[` literal; `localhost`, an IPv4 shape or a dotted name (`_` allowed:
//! `my_nas.lan`), with one trailing dot dropped and an empty or any digits
//! port; or one plain ASCII label (a letter, then letters, digits, `-` and
//! `_`: `router`) with a port, or without one after a user that is empty or
//! starts with a letter of any script (`élodie:secret@nas`; `10:30@office` is
//! a time and a place, and searched). Other text of that shape is refused
//! too: `from:alice@example.com`, `sip:alice@example.com`, and `time:10@home`
//! and `python:@property`, which are `admin:@router`'s shape. A non-ASCII
//! single label (`ルーター`) or a dotted number that is not an IPv4 shape
//! (`192.168.1`) is not such a host.
//!
//! The one-label host is how an intranet machine is typed: a letter, then
//! ASCII letters, digits and inner `-`, with a port of digits only that a
//! server is typed with: 80, 443, or 1024 to 65535. Without a port it is a
//! word (`router/`, `go/payroll`: `and/or` would be a host too). A lower port
//! is a number (`john3:16`, `postgres:16`, `error:404`), and so is one over
//! 65535 (`isbn:9780131103627` is searched); a label that starts with a digit
//! is not a name (`10:30` is a time), and neither is a scheme's name, in any
//! case (`tel:5060`, `sip:5060`, `ssh:2222`; the list is `scheme_name`'s).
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
    /// A scheme that must never be navigated from the bar, or a local path
    /// (`/…`, `~/…`, `./…`, `C:\…`, `\\server\…`, `$HOME/…`; the module's
    /// rule 2): `file:` typed without its name.
    Blocked,
    /// `user:password@host` (the shape is in the module docs) typed without a
    /// scheme: never searched, which would send the password to the engine,
    /// and never opened, where a guessed `https` may fall back to `http` and
    /// send it in the clear, and `bank.test:login@evil.test` opens
    /// `evil.test`. Typed with `https://`, it is a URL and opens; after a host
    /// typed by its name first, it is that host's path (the module's rule 4);
    /// after a leading `?` it is searched, as asked. Other text of that shape
    /// (`sip:alice@example.com`, `from:alice@example.com`) is refused too.
    Credentials,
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

/// Schemes that are not the web's, and not opened here. Any case.
fn unsupported(s: &str) -> bool {
    ["ftp", "ws", "wss", "mailto", "tel", "sms"]
        .iter()
        .any(|n| s.eq_ignore_ascii_case(n))
}

/// Names that are schemes elsewhere, so not an intranet host's: `sip:5060` is
/// not `https://sip:5060/`. Any case.
fn scheme_name(s: &str) -> bool {
    unsupported(s)
        || [
            "sip", "sips", "xmpp", "irc", "ssh", "git", "news", "urn", "intent", "chrome", "kai",
            "jar", "callto",
        ]
        .iter()
        .any(|n| s.eq_ignore_ascii_case(n))
}

/// What a folder's name starts with, after `/` or `\`.
fn name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | '~' | '$')
}

/// A local file's path, typed without `file:`: the module's rule 2.
fn is_local_path(s: &str) -> bool {
    let b = s.as_bytes();
    let drive =
        b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/');
    let rooted = s.starts_with('/') && s.trim_start_matches('/').starts_with(name_char);
    // `\Users\alice`: a name, then another `\` with no space right before it,
    // which `\frac{1}{2}`, `\alpha \beta` and `\n vs \r\n` do not have.
    let backslashed = s.strip_prefix('\\').is_some_and(|r| {
        let next = r.trim_start_matches(|c| name_char(c) || c == ' ');
        r.starts_with(name_char)
            && next.starts_with('\\')
            && !r[..r.len() - next.len()].ends_with(' ')
    });
    // `./x`, `../x` and `..//x`, not `./ vs ../`.
    let relative = ["./", "../"].iter().any(|p| {
        s.strip_prefix(p)
            .is_some_and(|r| r.trim_start_matches('/').starts_with(name_char))
    });
    drive
        || rooted
        || backslashed
        || s.starts_with("\\\\")
        || relative
        || is_home(s)
        || is_variable(s)
}

/// `~/` or `~user/`, the user an ASCII letter, then letters, digits, `.`, `_`
/// and `-` (`~5/10` is about half).
fn is_home(s: &str) -> bool {
    s.strip_prefix('~').is_some_and(|r| {
        let after = r.trim_start_matches(|c: char| {
            c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')
        });
        (after.len() == r.len() || r.starts_with(|c: char| c.is_ascii_alphabetic()))
            && after.starts_with('/')
    })
}

/// `%NAME%`, `${NAME}` or `$NAME`, then `/` or `\`: a folder an environment
/// variable names. A name is an ASCII letter or `_`, then letters, digits and
/// `_` (`$5/month` is a price); a bare `$NAME` is only a [`folder_variable`]
/// (`$BTC/USD` is a pair of cashtags).
fn is_variable(s: &str) -> bool {
    /// What follows a variable's name at the front of `r`, if one is there.
    fn name(r: &str) -> Option<&str> {
        let after = r.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || c == '_');
        (after.len() < r.len() && !r.starts_with(|c: char| c.is_ascii_digit())).then_some(after)
    }
    let after = if let Some(r) = s.strip_prefix('%') {
        name(r).and_then(|r| r.strip_prefix('%'))
    } else if let Some(r) = s.strip_prefix("${") {
        name(r).and_then(|r| r.strip_prefix('}'))
    } else {
        s.strip_prefix('$')
            .and_then(|r| name(r).filter(|a| folder_variable(&r[..r.len() - a.len()])))
    };
    after.is_some_and(|r| r.starts_with(['/', '\\']))
}

/// The variables a bare `$NAME/` is a folder for, in any case (PowerShell's
/// `$home\Documents`): HOME, USERPROFILE, APPDATA, LOCALAPPDATA, TEMP, TMP,
/// TMPDIR, PWD and XDG_ then a name.
fn folder_variable(name: &str) -> bool {
    const NAMES: [&str; 8] = [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "TEMP",
        "TMP",
        "TMPDIR",
        "PWD",
    ];
    let xdg = name.len() > 4 && name.as_bytes()[..4].eq_ignore_ascii_case(b"XDG_");
    xdg || NAMES.iter().any(|n| name.eq_ignore_ascii_case(n))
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

/// `:` then a port the URL parser takes (digits only, leading zeros and all,
/// at most 65535) that a server is typed with: 80, 443, or 1024 and up
/// (`john3:16` and `error:404` are not).
fn is_server_port(port: &str) -> bool {
    port.strip_prefix(':')
        .filter(|d| !d.is_empty())
        .and_then(|d| {
            d.bytes().try_fold(0u32, |n, b| {
                let n = n * 10 + u32::from(b.wrapping_sub(b'0'));
                (b.is_ascii_digit() && n <= 65535).then_some(n)
            })
        })
        .is_some_and(|n| n == 80 || n == 443 || n >= 1024)
}

/// One plain ASCII label, an intranet name: a letter, then letters, digits and
/// inner `-`; not a scheme's name (`tel:5060`, `sip:5060`).
fn is_label(host: &str) -> bool {
    host.starts_with(|c: char| c.is_ascii_alphabetic())
        && !host.ends_with('-')
        && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !scheme_name(host)
}

fn is_ipv4_shape(host: &str) -> bool {
    let mut parts = 0;
    host.split('.').all(|p| {
        parts += 1;
        !p.is_empty() && p.len() <= 3 && p.bytes().all(|b| b.is_ascii_digit())
    }) && parts == 4
}

/// `name.tld`; `underscore` lets a label hold `_` (`my_nas.lan`).
fn is_domain_shape(host: &str, underscore: bool) -> bool {
    let mut labels = 0;
    let mut last = "";
    let plain = host.split('.').all(|l| {
        labels += 1;
        last = l;
        !l.is_empty()
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.chars()
                .all(|c| c.is_alphanumeric() || c == '-' || (underscore && c == '_'))
    });
    plain && labels >= 2 && last.chars().count() >= 2 && !last.bytes().all(|b| b.is_ascii_digit())
}

/// Whether `authority` (up to the first `/`, `?` or `#`) is a host that is
/// typed as a bare URL; `labels` lets one plain label with a port be one.
fn is_host_like(authority: &str, labels: bool) -> bool {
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
        || is_domain_shape(host, false)
        || (labels && is_label(host) && is_server_port(port))
}

/// Invisible format characters that pasted text carries: the soft hyphen,
/// the Arabic letter mark, the Mongolian vowel separator, the zero-width
/// space, joiners and direction marks, the bidi embeddings, overrides and
/// isolates (Windows puts U+202A before a path copied from a file's
/// Security tab), the word joiner and invisible operators, and the BOM.
fn invisible(c: char) -> bool {
    matches!(
        c,
        '\u{AD}'
            | '\u{61C}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
    )
}

/// Taken off both ends: space and the control characters below it, white
/// space, and the [`invisible`] characters.
fn trimmed(c: char) -> bool {
    c <= ' ' || c.is_whitespace() || invisible(c)
}

/// White space or a control character: text with one inside is not a URL.
fn spaced(c: char) -> bool {
    c.is_whitespace() || c.is_control()
}

/// `user:password@host`, the module's shape. Linear: each `@` after the first
/// `:` is tried once, and the host it starts ends at the next `@` at most.
fn has_password(text: &str) -> bool {
    let Some((user, after)) = text.split_once(':') else {
        return false;
    };
    if user.contains(char::is_whitespace) || after.starts_with(char::is_whitespace) {
        return false;
    }
    let lettered = user.is_empty() || user.starts_with(char::is_alphabetic);
    after.match_indices('@').any(|(i, _)| {
        // `site:twitter.com @nasa`: an `@` after white space starts a handle.
        if after[..i].ends_with(char::is_whitespace) {
            return false;
        }
        let rest = &after[i + 1..];
        let end = rest
            .find(|c: char| matches!(c, '/' | '?' | '#' | '@' | '\\') || spaced(c) || invisible(c))
            .unwrap_or(rest.len());
        is_password_host(&rest[..end], lettered)
    })
}

/// The host after a password, which need not be one the bar would open: see
/// the module's shape. `lettered`: the user is empty or starts with a letter,
/// so one bare label is a host.
fn is_password_host(authority: &str, lettered: bool) -> bool {
    if authority.starts_with('[') || is_host_like(authority, true) {
        return true;
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if !port.unwrap_or("").bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let host = host.strip_suffix('.').unwrap_or(host);
    let label = host.starts_with(|c: char| c.is_ascii_alphabetic())
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
    host.eq_ignore_ascii_case("localhost")
        || is_ipv4_shape(host)
        || is_domain_shape(host, true)
        || (label && (port.is_some() || lettered))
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
    let text = typed.trim_matches(trimmed);
    if text.is_empty() {
        return Err(Refused::Empty);
    }
    if is_local_path(text) {
        return Err(Refused::Blocked);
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
    let end = text.find(['/', '?', '#']).unwrap_or(text.len());
    let authority = &text[..end];
    let opens = !text.contains(spaced) && !authority.contains('@') && is_host_like(authority, true);
    // A password opens only in the path of a host typed by its name first: a
    // one-label host may be its user (`admin:1234/abc@router.lan`).
    if has_password(text) && !(opens && is_host_like(authority, false)) {
        return Err(Refused::Credentials);
    }
    if !opens {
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
