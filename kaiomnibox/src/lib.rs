//! What the address bar does with typed text: [`decide`].
//!
//! The rules, in order:
//!
//! 1. White space, control characters (C0, DEL and C1), and the characters
//!    that draw as nothing and that pasted text carries, Unicode's
//!    Default_Ignorable_Code_Point (U+00AD, U+034F, U+061C, U+115F-U+1160,
//!    U+17B4-U+17B5, U+180B-U+180F, U+200B-U+200F, U+202A-U+202E,
//!    U+2060-U+206F, U+3164, U+FE00-U+FE0F, U+FEFF, U+FFA0, U+FFF0-U+FFF8,
//!    U+1BCA0-U+1BCA3, U+1D173-U+1D17A and U+E0000-U+E0FFF), go from both
//!    ends. Nothing left is [`Refused::Empty`]; more than [`MAX_INPUT`] bytes
//!    is [`Refused::TooLong`], said before the text is read.
//! 2. A local path is [`Refused::Blocked`], spaces and all: it is the `file:`
//!    case typed without its scheme, and its folder and file names are not the
//!    search engine's. A path is one or more `/` then a name (a letter, digit,
//!    `.`, `_`, `-`, `~` or `$`); `~/` or `~user/`; `./` or `../`, then a name
//!    after any more `/`; any of those with `\` for `/` (`~\Documents\x`,
//!    `.\x`, `..\..\Users\x`); a drive letter then `:\` or `:/`; `\\` (UNC,
//!    `\\?\` and `\\.\` too); `\` then a name then `\` with no space right
//!    before it (`\Users\alice\…`, `\Program Files\…`); or an environment
//!    variable, `%NAME%`, `${NAME}`, or `$NAME` for HOME, USERPROFILE, APPDATA,
//!    LOCALAPPDATA, TEMP, TMP, TMPDIR, PWD or XDG_… in any case, then `/` or
//!    `\`. `c:foo` is not one, and neither is a lone `/`, `/` then a space,
//!    `~alice`, `$HOME`, `./ vs ../` or `\frac{1}{2}`: no folder's name
//!    follows, so nothing private is sent, and they go on to be searched. Nor
//!    are `\alpha \beta` and `\n vs \r\n` (LaTeX and escapes) or `$BTC/USD`
//!    (cashtags), searched far more often than typed as paths. Text that
//!    starts and ends with a matching pair of quotes or brackets (`"…"`,
//!    `'…'`, `` `…` ``, `<…>`, `(…)`, `“…”`, `‘…’`, `«…»` or `「…」`: Windows
//!    Explorer's "Copy as path" always adds `"`) is checked inside too,
//!    trimmed as in rule 1, and inside any more pairs. So is text that
//!    starts with an opener, read from the first character after its openers
//!    and any white space among them, whatever follows (`"C:\x".`, a CSV
//!    cell `"C:\x",`, `„…“`, `[…]`, `{…}`, a quote never closed). The
//!    openers are `"`, `'`, `` ` ``, `<`, `(`, `[`, `{`, `“`, `‘`, `«`, `「`,
//!    `„`, `‚`, `»`, `”`, `’`, `『`, `【`, `《`, `‹`, `＂`, `（` and `［`. A path
//!    there, or a scheme rule 3 blocks, is [`Refused::Blocked`]; a password
//!    (rule 4), or a URL typed with `http://` or `https://` that has userinfo
//!    (an `@` before its path: `"https://ghp_token@github.com/x"`), is
//!    [`Refused::Credentials`], unless the text opens as typed (`[::1]/@me`:
//!    a `[` that starts an IPv6 literal opens no quote, and rule 4 decides).
//!    Anything else is decided as typed, the quotes and all
//!    (`"https://mastodon.social/@Gargron"` is searched). So an `@` then a
//!    host's shape in the path of a URL in quotes is a password in any
//!    quotes, and refused (`"https://example.com/@evil.com"`,
//!    `` `example.com/x:y@z.test` ``): in quotes it is not opened, and a
//!    search would send what may be one (`"https://x.test/admin:pw@nas.lan"`).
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
//! 5. Text that holds U+202D or U+202E (a bidi override) anywhere, the ends
//!    included, never opens, its scheme typed or not: a field that draws bidi
//!    shows it reversed. What rules 2 to 4 refuse is still refused (a
//!    password typed with `https://` is [`Refused::Credentials`]); the rest
//!    is a search.
//!
//! A password is `user:password@host`. The user is the text before the first
//! `:`, with no white space in it (`how to log in: admin@router` is a
//! sentence). The password does not start with white space (`RE: lunch@noon`)
//! and may hold anything after that: spaces, `@`, `/`, `?` and `#`. The host
//! follows any `@` after that `:` with no white space right before it (an `@`
//! after a space starts a handle: `site:twitter.com @nasa` and
//! `Subject:Hello @team` are searched, and so is a password that ends in a
//! space), and ends at the first character a host cannot hold: anything but
//! a letter or digit of any script, `.`, `-`, `_`, a port's `:`, a `[` first,
//! and the default-ignorable characters of rule 1, which are skipped (one
//! right after the `@` or inside an IPv4 host hides nothing). So punctuation
//! after it ends it (`admin:hunter2@router.lan,`, `…lan”`, `…lan]`, `…lan。`).
//! It need not be one the bar would open: one it opens; any `[` literal;
//! `localhost`, an IPv4 shape or a dotted name (`_` allowed: `my_nas.lan`),
//! with one trailing dot dropped and an empty or any digits port; or one
//! plain ASCII label (a letter, then letters, digits, `-` and `_`: `router`)
//! with a port, or without one after a user that is empty or starts with a
//! letter of any script (`élodie:secret@nas`; `10:30@office` is a time and a
//! place, and searched). Other text of that shape is refused too:
//! `from:alice@example.com`, `sip:alice@example.com`, and `time:10@home` and
//! `python:@property`, which are `admin:@router`'s shape. A non-ASCII single
//! label (`ルーター`) or a dotted number that is not an IPv4 shape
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
    /// (`/…`, `~/…`, `./…`, `.\…`, `C:\…`, `\\server\…`, `$HOME/…`, in quotes
    /// or brackets or after an opener too; the module's rule 2): `file:` typed
    /// without its name.
    Blocked,
    /// `user:password@host` (the shape is in the module docs) typed without a
    /// scheme: never searched, which would send the password to the engine,
    /// and never opened, where a guessed `https` may fall back to `http` and
    /// send it in the clear, and `bank.test:login@evil.test` opens
    /// `evil.test`. Typed with `https://`, it is a URL and opens; after a host
    /// typed by its name first, it is that host's path (the module's rule 4);
    /// after a leading `?` it is searched, as asked. In a matching pair of
    /// `"…"`, `'…'`, `` `…` ``, `<…>`, `(…)`, `“…”`, `‘…’`, `«…»` or `「…」`,
    /// after an opener (one of those pairs' first characters, or `[`, `{`,
    /// `„`, `‚`, `»`, `”`, `’`, `『`, `【`, `《`, `‹`, `＂`, `（` or `［`; not a
    /// `[` that starts an IPv6 literal), or with a bidi override in the text
    /// (rules 2 and 5), it is refused, its scheme typed or not. Other text of
    /// that shape (`sip:alice@example.com`, `from:alice@example.com`) is
    /// refused too.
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
    // `./x`, `../x`, `..//x` and `.\x`, not `./ vs ../`.
    let relative = ["./", "../", ".\\", "..\\"].iter().any(|p| {
        s.strip_prefix(p)
            .is_some_and(|r| r.trim_start_matches(['/', '\\']).starts_with(name_char))
    });
    drive
        || rooted
        || backslashed
        || s.starts_with("\\\\")
        || relative
        || is_home(s)
        || is_variable(s)
}

/// `~/` or `~user/`, or with `\`, the user an ASCII letter, then letters,
/// digits, `.`, `_` and `-` (`~5/10` is about half).
fn is_home(s: &str) -> bool {
    s.strip_prefix('~').is_some_and(|r| {
        let after = r.trim_start_matches(|c: char| {
            c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')
        });
        (after.len() == r.len() || r.starts_with(|c: char| c.is_ascii_alphabetic()))
            && after.starts_with(['/', '\\'])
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

/// Four parts of one to three ASCII digits, split by `.`.
fn is_ipv4_shape(host: impl Iterator<Item = char>) -> bool {
    let (mut parts, mut digits) = (1, 0);
    for c in host {
        match c {
            '.' if digits > 0 => (parts, digits) = (parts + 1, 0),
            '0'..='9' if digits < 3 => digits += 1,
            _ => return false,
        }
    }
    parts == 4 && digits > 0
}

/// `name.tld`: two or more labels of letters, digits and inner `-`, the last
/// of two or more characters and not all digits; `underscore` lets a label
/// hold `_` (`my_nas.lan`).
fn is_domain_shape(host: impl Iterator<Item = char>, underscore: bool) -> bool {
    let (mut labels, mut len, mut digits, mut last) = (1, 0, true, '.');
    for c in host {
        if c == '.' {
            if len == 0 || last == '-' {
                return false;
            }
            (labels, len, digits) = (labels + 1, 0, true);
        } else if c.is_alphanumeric() || (c == '-' && len > 0) || (underscore && c == '_') {
            (len, digits) = (len + 1, digits && c.is_ascii_digit());
        } else {
            return false;
        }
        last = c;
    }
    labels >= 2 && len >= 2 && !digits && last != '-'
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
        || is_ipv4_shape(host.chars())
        || is_domain_shape(host.chars(), false)
        || (labels && is_label(host) && is_server_port(port))
}

/// Unicode's Default_Ignorable_Code_Point characters, which draw as nothing
/// and which pasted text carries: the soft hyphen, the combining grapheme
/// joiner, the Arabic letter mark, the Hangul fillers, the Khmer inherent
/// vowels, the Mongolian variation selectors and vowel separator, the
/// zero-width space, joiners and direction marks, the bidi embeddings,
/// overrides and isolates (Windows puts U+202A before a path copied from a
/// file's Security tab), the word joiner, invisible operators and deprecated
/// format characters, the variation selectors, the BOM, the shorthand format
/// controls, the musical beam and phrase controls, the tags, and the code
/// points kept unassigned among them. A fixed table: core has no property API.
fn invisible(c: char) -> bool {
    matches!(
        c,
        '\u{AD}'
            | '\u{34F}'
            | '\u{61C}'
            | '\u{115F}'..='\u{1160}'
            | '\u{17B4}'..='\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF0}'..='\u{FFF8}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0000}'..='\u{E0FFF}'
    )
}

/// `s` with the [`invisible`] characters skipped.
fn visible(s: &str) -> impl Iterator<Item = char> + '_ {
    s.chars().filter(|&c| !invisible(c))
}

/// Taken off both ends: white space, control characters (C0, DEL and C1),
/// and the [`invisible`] characters.
fn trimmed(c: char) -> bool {
    c.is_whitespace() || c.is_control() || invisible(c)
}

/// White space or a control character: text with one inside is not a URL.
fn spaced(c: char) -> bool {
    c.is_whitespace() || c.is_control()
}

/// How long the password's host at the front of `rest` is: up to the first
/// character a host cannot hold, anything but a letter or digit of any
/// script, `.`, `-`, `_`, a port's `:` and a `[` first, the [`invisible`]
/// characters skipped. Any punctuation around a host in a sentence or a list
/// ends it (`admin:hunter2@router.lan,`, `…lan”`, `…lan]`, `…lan。`).
fn host_len(rest: &str) -> usize {
    let mut first = true;
    rest.char_indices()
        .find(|&(_, c)| {
            let host = c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ':');
            let ends = !host && !invisible(c) && !(first && c == '[');
            first &= invisible(c);
            ends
        })
        .map_or(rest.len(), |(i, _)| i)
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
        is_password_host(&rest[..host_len(rest)], lettered)
    })
}

/// The host after a password, which need not be one the bar would open: see
/// the module's shape. It is read with the [`invisible`] characters skipped,
/// so one right after the `@` or inside an IPv4 host hides nothing.
/// `lettered`: the user is empty or starts with a letter, so one bare label is
/// a host.
fn is_password_host(authority: &str, lettered: bool) -> bool {
    if visible(authority).next() == Some('[') || is_host_like(authority, true) {
        return true;
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if !visible(port.unwrap_or("")).all(|c| c.is_ascii_digit()) {
        return false;
    }
    let host = host.trim_end_matches(invisible);
    let host = host.strip_suffix('.').unwrap_or(host);
    let label = visible(host)
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic())
        && visible(host).all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    visible(host)
        .map(|c| c.to_ascii_lowercase())
        .eq("localhost".chars())
        || is_ipv4_shape(visible(host))
        || is_domain_shape(visible(host), true)
        || (label && (port.is_some() || lettered))
}

/// Up to the first `/`, `?` or `#`: where the host is in a URL typed without
/// its scheme.
fn authority(text: &str) -> &str {
    &text[..text.find(['/', '?', '#']).unwrap_or(text.len())]
}

/// Whether `text` opens as `https://` and what was typed (the module's rule
/// 4): no white space or control character, no `@` before the path, and a
/// host's shape.
fn would_open(text: &str) -> bool {
    let authority = authority(text);
    !text.contains(spaced) && !authority.contains('@') && is_host_like(authority, true)
}

/// Whether `text` holds a password ([`has_password`]) to refuse. When the text
/// `opens`, one in the path of a host typed by its name first opens with it; a
/// one-label host is not such a name, as it may be the password's user
/// (`admin:1234/abc@router.lan`).
fn refused_password(text: &str, opens: bool) -> bool {
    has_password(text) && !(opens && is_host_like(authority(text), false))
}

/// Whether the URL after `http:` or `https:` (`rest`) has userinfo: an `@` in
/// its authority, which the URL parser reads after any `/` and `\` (tabs and
/// newlines skipped) up to the next `/`, `\`, `?` or `#`. Userinfo with no `:`
/// counts: a token (`https://ghp_token@github.com`).
fn has_userinfo(rest: &str) -> bool {
    let r = rest.trim_start_matches(['/', '\\', '\t', '\n', '\r']);
    r[..r.find(['/', '\\', '?', '#']).unwrap_or(r.len())].contains('@')
}

/// The quotes and brackets a pasted path or password comes in: Windows
/// Explorer's "Copy as path" always adds `"`.
const PAIRS: [(char, char); 9] = [
    ('"', '"'),
    ('\'', '\''),
    ('`', '`'),
    ('<', '>'),
    ('(', ')'),
    ('\u{201C}', '\u{201D}'),
    ('\u{2018}', '\u{2019}'),
    ('\u{AB}', '\u{BB}'),
    ('\u{300C}', '\u{300D}'),
];

/// What the matching pair of [`PAIRS`] that `text` starts and ends with
/// holds, trimmed as rule 1 trims, and what any more pairs inside hold;
/// `text` when it is in none. Linear: each pair taken off is two characters.
fn inside(mut text: &str) -> &str {
    while let Some(inner) = PAIRS
        .iter()
        .find_map(|&(open, close)| text.strip_prefix(open)?.strip_suffix(close))
    {
        text = inner.trim_matches(trimmed);
    }
    text
}

/// What opens a quote or a bracket that a pasted path or password may come
/// after, its end missing or followed by more: the first characters of
/// [`PAIRS`], and `[`, `{`, `„`, `‚`, `»`, `”`, `’`, `『`, `【`, `《`, `‹`, `＂`,
/// `（` and `［`.
const OPENERS: [char; 23] = [
    '"', '\'', '`', '<', '(', '\u{201C}', '\u{2018}', '\u{AB}', '\u{300C}', '[', '{', '\u{201E}',
    '\u{201A}', '\u{BB}', '\u{201D}', '\u{2019}', '\u{300E}', '\u{3010}', '\u{300A}', '\u{2039}',
    '\u{FF02}', '\u{FF08}', '\u{FF3B}',
];

/// `text` from the first character after the [`OPENERS`] at its front, and
/// any white space among them.
fn opened(text: &str) -> &str {
    text.trim_start_matches(|c: char| OPENERS.contains(&c) || trimmed(c))
}

/// What rule 2 refuses in `inner`, what quotes or brackets hold or what
/// follows an opener: a path or a scheme rule 3 blocks; then, unless the text
/// is a `host` that opens as typed (its `[` opens an IPv6 literal, not a
/// quote, and rule 4 decides it), a URL typed with `http(s)://` that has
/// userinfo, read as the URL parser reads it (an `@` in its path is not
/// one), or else a password, which a host typed by its name first keeps in
/// its path unless the text is `reversed` (rule 5).
fn pasted(inner: &str, host: bool, reversed: bool) -> Result<(), Refused> {
    let found = scheme(inner);
    let name = found.as_ref().map_or("", |(n, len, _)| scheme_str(n, *len));
    if is_local_path(inner) || blocked(name) {
        return Err(Refused::Blocked);
    }
    let password = !host
        && match &found {
            Some((_, _, rest)) if matches!(name, "http" | "https") => has_userinfo(rest),
            _ => refused_password(inner, !reversed && would_open(inner)),
        };
    if password {
        return Err(Refused::Credentials);
    }
    Ok(())
}

/// The name [`scheme`] found, or `""` when it is longer than any here.
fn scheme_str(name: &[u8; SCHEME_MAX], n: usize) -> &str {
    name.get(..n)
        .and_then(|b| core::str::from_utf8(b).ok())
        .unwrap_or("")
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
    // A field that draws bidi shows text with an override reversed: it never
    // opens (rule 5).
    let reversed = typed.contains(['\u{202D}', '\u{202E}']);
    // In quotes or brackets, or after an opener, the text is checked for a
    // path, a blocked scheme and a password too (rule 2).
    let host = would_open(text);
    for inner in [inside(text), opened(text)] {
        if inner.len() < text.len() {
            pasted(inner, host, reversed)?;
        }
    }
    if let Some((name, n, rest)) = scheme(text) {
        let name = scheme_str(&name, n);
        if blocked(name) {
            return Err(Refused::Blocked);
        }
        let web = matches!(name, "http" | "https");
        let plain: Option<String> = (web && !reversed).then(|| {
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
        if !web && !host_and_port && (unsupported(name) || rest.starts_with("//")) {
            return Err(Refused::Unsupported);
        }
    }
    if let Some(q) = text.strip_prefix('?') {
        return search(q, template);
    }
    let opens = !reversed && host;
    if refused_password(text, opens) {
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
