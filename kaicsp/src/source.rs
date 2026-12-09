//! Source expressions (CSP3 2.3.1), the URL as given, and the URL matching
//! algorithms (CSP3 6.7.2.6 to 6.7.2.11).

use alloc::string::String;

use crate::Url;

/// A byte range of the policy's text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Span(u32, u32);

impl Span {
    fn new(base: usize, a: usize, b: usize) -> Self {
        Span((base + a) as u32, (base + b) as u32)
    }

    pub(crate) fn of(self, text: &str) -> &str {
        &text[self.0 as usize..self.1 as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Alg {
    Sha256,
    Sha384,
    Sha512,
}

/// A host-part: `*`, `*.` and a suffix (kept with its leading dot), or a host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HostPat {
    Any,
    Suffix(Span),
    Exact(Span),
}

/// A port-part: none written, `*`, a number, or digits past 65535.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PortPat {
    Unset,
    Any,
    Num(u16),
    Never,
}

/// A source expression kept for matching.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Src {
    Star,
    SelfKw,
    Scheme(Span),
    Host {
        scheme: Option<Span>,
        host: HostPat,
        port: PortPat,
        path: Option<Span>,
    },
    Nonce(Span),
    Hash(Alg, Span),
}

/// What one token of a source list is.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Token {
    None,
    UnsafeInline,
    StrictDynamic,
    /// A keyword this crate does not act on (`'unsafe-eval'`, ...).
    Keyword,
    Src(Src),
    /// Not a source expression.
    Invalid,
}

fn eq(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// `scheme = ALPHA *( ALPHA / DIGIT / "+" / "-" / "." )` (RFC 3986).
pub(crate) fn is_scheme(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b[0].is_ascii_alphabetic()
        && b.iter()
            .all(|&c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.'))
}

/// `base64-value = 1*( ALPHA / DIGIT / "+" / "/" / "-" / "_" ) *2( "=" )`.
fn is_base64_value(s: &str) -> bool {
    let body = s.trim_end_matches('=');
    !body.is_empty()
        && s.len() - body.len() <= 2
        && body
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/' | b'-' | b'_'))
}

/// `1*host-char *( "." 1*host-char )`, `host-char = ALPHA / DIGIT / "-"`.
fn is_host(s: &str) -> bool {
    !s.is_empty()
        && s.split('.')
            .all(|l| !l.is_empty() && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'))
}

/// RFC 3986 `path-absolute`: `/`, then segments of `pchar`, the first not
/// empty, less `;` and `,` (CSP3's path-part excludes them, as they end a
/// directive or a policy).
fn is_path(s: &str) -> bool {
    let b = s.as_bytes();
    if b.first() != Some(&b'/') || b.get(1) == Some(&b'/') {
        return false;
    }
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'%' {
            if !(i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit()) {
                return false;
            }
            i += 3;
            continue;
        }
        let ok = c.is_ascii_alphanumeric()
            || matches!(
                c,
                b'/' | b'-'
                    | b'.'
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
                    | b'='
                    | b':'
                    | b'@'
            );
        if !ok {
            return false;
        }
        i += 1;
    }
    true
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.get(..prefix.len())?;
    eq(head, prefix).then(|| &s[prefix.len()..])
}

/// One token of a source list (ASCII, not empty), at `base` in the policy's
/// text.
pub(crate) fn parse(tok: &str, base: usize) -> Token {
    if tok == "*" {
        return Token::Src(Src::Star);
    }
    if tok.starts_with('\'') {
        return quoted(tok, base);
    }
    if let Some(s) = tok.strip_suffix(':') {
        return if is_scheme(s) {
            Token::Src(Src::Scheme(Span::new(base, 0, s.len())))
        } else {
            Token::Invalid
        };
    }
    host_source(tok, base)
}

/// keyword-source, nonce-source and hash-source, ASCII case-insensitive.
fn quoted(tok: &str, base: usize) -> Token {
    if tok.len() < 3 || !tok.ends_with('\'') {
        return Token::Invalid;
    }
    let inner = &tok[1..tok.len() - 1];
    let value = |prefix: usize| {
        let v = &inner[prefix..];
        is_base64_value(v).then(|| Span::new(base, 1 + prefix, 1 + inner.len()))
    };
    if strip_prefix_ci(inner, "nonce-").is_some() {
        return value(6).map_or(Token::Invalid, |sp| Token::Src(Src::Nonce(sp)));
    }
    for (name, alg) in [
        ("sha256-", Alg::Sha256),
        ("sha384-", Alg::Sha384),
        ("sha512-", Alg::Sha512),
    ] {
        if strip_prefix_ci(inner, name).is_some() {
            return value(7).map_or(Token::Invalid, |sp| Token::Src(Src::Hash(alg, sp)));
        }
    }
    if !inner
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || c == b'-')
    {
        return Token::Invalid;
    }
    if eq(inner, "none") {
        Token::None
    } else if eq(inner, "self") {
        Token::Src(Src::SelfKw)
    } else if eq(inner, "unsafe-inline") {
        Token::UnsafeInline
    } else if eq(inner, "strict-dynamic") {
        Token::StrictDynamic
    } else {
        Token::Keyword
    }
}

/// `host-source = [ scheme-part "://" ] host-part [ ":" port-part ] [ path-part ]`.
fn host_source(tok: &str, base: usize) -> Token {
    let (scheme, at) = match tok.find("://") {
        Some(i) if is_scheme(&tok[..i]) => (Some(Span::new(base, 0, i)), i + 3),
        _ => (None, 0),
    };
    let rest = &tok[at..];
    let host_end = rest.find([':', '/']).unwrap_or(rest.len());
    let host = &rest[..host_end];
    let host = if host == "*" {
        HostPat::Any
    } else if let Some(h) = host.strip_prefix("*.") {
        if !is_host(h) {
            return Token::Invalid;
        }
        HostPat::Suffix(Span::new(base, at + 1, at + host_end))
    } else if is_host(host) {
        HostPat::Exact(Span::new(base, at, at + host_end))
    } else {
        return Token::Invalid;
    };
    let mut i = host_end;
    let port = if rest[i..].starts_with(':') {
        let end = rest[i + 1..].find('/').map_or(rest.len(), |j| i + 1 + j);
        let p = &rest[i + 1..end];
        i = end;
        if p == "*" {
            PortPat::Any
        } else if !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()) {
            port_number(p).map_or(PortPat::Never, PortPat::Num)
        } else {
            return Token::Invalid;
        }
    } else {
        PortPat::Unset
    };
    let path = if i < rest.len() {
        if !is_path(&rest[i..]) {
            return Token::Invalid;
        }
        Some(Span::new(base, at + i, at + rest.len()))
    } else {
        None
    };
    Token::Src(Src::Host {
        scheme,
        host,
        port,
        path,
    })
}

/// ASCII digits as a port, none past 65535.
pub(crate) fn port_number(p: &str) -> Option<u16> {
    if p.is_empty() || !p.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let mut n: u32 = 0;
    for c in p.bytes() {
        n = n * 10 + u32::from(c - b'0');
        if n > 65535 {
            return None;
        }
    }
    Some(n as u16)
}

/// The URL Standard's special schemes with a default port.
fn default_port(scheme: &str) -> Option<u16> {
    [
        ("http", 80),
        ("https", 443),
        ("ws", 80),
        ("wss", 443),
        ("ftp", 21),
    ]
    .iter()
    .find(|(s, _)| eq(s, scheme))
    .map(|&(_, p)| p)
}

/// A URL that is well formed, its port made null when it is the default.
#[derive(Clone, Copy, Debug)]
pub(crate) struct U<'a> {
    scheme: &'a str,
    host: &'a str,
    port: Option<u16>,
    path: &'a str,
    /// The path's segments (one more than its `/`s), counted once per check.
    segments: usize,
    /// The host is a domain (not an IP address, an opaque host or empty).
    domain: bool,
    /// The URL has a tuple origin (a special scheme and a host).
    tuple: bool,
}

/// The URL Standard's "ends in a number" for a host: its last label is digits
/// or `0x` and hex, so the URL parser read it as an IPv4 address.
fn ends_in_number(h: &str) -> bool {
    let h = h.strip_suffix('.').unwrap_or(h);
    let last = h.rsplit('.').next().unwrap_or("");
    if !last.is_empty() && last.bytes().all(|c| c.is_ascii_digit()) {
        return true;
    }
    strip_prefix_ci(last, "0x").is_some_and(|x| x.bytes().all(|c| c.is_ascii_hexdigit()))
}

/// Checks the host: `Some(true)` for an IP address, `Some(false)` for a name
/// or empty, `None` when it is not a host a URL parser leaves.
fn host_kind(h: &str) -> Option<bool> {
    if let Some(inner) = h.strip_prefix('[') {
        let inner = inner.strip_suffix(']')?;
        let ok = !inner.is_empty()
            && inner
                .bytes()
                .all(|c| c.is_ascii_hexdigit() || c == b':' || c == b'.');
        return ok.then_some(true);
    }
    let ok = h
        .bytes()
        .all(|c| c.is_ascii_graphic() && !b"#%/:<>?@[\\]^|".contains(&c));
    ok.then(|| ends_in_number(h))
}

/// A single-dot or double-dot path segment, with `%2e` for either dot in any
/// case (the URL Standard's; webnet's referrer refuses the same).
fn dot_segment(seg: &str) -> bool {
    let b = seg.as_bytes();
    let mut i = 0;
    let mut dots = 0;
    while i < b.len() {
        if b[i] == b'.' {
            i += 1;
        } else if b.len() >= i + 3 && b[i] == b'%' && b[i + 1] == b'2' && (b[i + 2] | 0x20) == b'e'
        {
            i += 3;
        } else {
            return false;
        }
        dots += 1;
    }
    dots == 1 || dots == 2
}

/// A tuple URL's path as the URL parser leaves it: from `/`, with no `\`
/// (which it reads as `/`), no `?` or `#`, and no `.` or `..` segment (which
/// it resolves).
fn canonical_path(p: &str) -> bool {
    p.starts_with('/') && !p.contains(['\\', '?', '#']) && !p.split('/').any(dot_segment)
}

/// The caller's URL checked: `None` when a part is not well formed (for a
/// tuple URL, a path the URL parser never leaves too), or the scheme is
/// `javascript` (script, not a fetch), and then it matches nothing.
pub(crate) fn url<'a>(u: &Url<'a>) -> Option<U<'a>> {
    if !is_scheme(u.scheme) || eq(u.scheme, "javascript") {
        return None;
    }
    let default = default_port(u.scheme);
    let ip = host_kind(u.host)?;
    let port = if u.port.is_empty() {
        None
    } else {
        Some(port_number(u.port)?)
    };
    if u.host.is_empty() && (default.is_some() || port.is_some()) {
        return None;
    }
    if !u.path.bytes().all(|c| (0x20..0x7f).contains(&c)) {
        return None;
    }
    let special = default.is_some() && !u.host.is_empty();
    if special && !canonical_path(u.path) {
        return None;
    }
    Some(U {
        scheme: u.scheme,
        host: u.host,
        port: if port == default { None } else { port },
        path: u.path,
        segments: u.path.bytes().filter(|&c| c == b'/').count() + 1,
        domain: special && !ip,
        tuple: special,
    })
}

/// The origin `'self'` stands for (the policy's self-origin).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    Opaque,
    Tuple {
        scheme: String,
        host: String,
        port: Option<u16>,
    },
}

impl Origin {
    pub(crate) fn of(document: &Url<'_>) -> Origin {
        match url(document) {
            Some(u) if u.tuple => Origin::Tuple {
                scheme: u.scheme.to_ascii_lowercase(),
                host: u.host.to_ascii_lowercase(),
                port: u.port,
            },
            _ => Origin::Opaque,
        }
    }

    fn scheme(&self) -> Option<&str> {
        match self {
            Origin::Opaque => None,
            Origin::Tuple { scheme, .. } => Some(scheme),
        }
    }
}

/// CSP3 6.7.2.8 "scheme-part matching": the same scheme, or a secure upgrade.
fn scheme_part_match(a: &str, b: &str) -> bool {
    eq(a, b)
        || (eq(a, "http") && eq(b, "https"))
        || (eq(a, "ws") && (eq(b, "wss") || eq(b, "http") || eq(b, "https")))
        || (eq(a, "wss") && eq(b, "https"))
}

/// CSP3 6.7.2.9 "host-part matching". Only a domain matches.
fn host_part_match(p: HostPat, text: &str, u: &U<'_>) -> bool {
    if !u.domain {
        return false;
    }
    match p {
        HostPat::Any => true,
        HostPat::Suffix(sp) => {
            let s = sp.of(text);
            u.host.len() >= s.len() && eq(&u.host[u.host.len() - s.len()..], s)
        }
        HostPat::Exact(sp) => eq(sp.of(text), u.host),
    }
}

/// CSP3 6.7.2.10 "port-part matching".
fn port_part_match(p: PortPat, u: &U<'_>) -> bool {
    match p {
        PortPat::Any => true,
        PortPat::Never => false,
        PortPat::Unset => u.port.is_none(),
        PortPat::Num(n) => {
            u.port == Some(n) || (u.port.is_none() && default_port(u.scheme) == Some(n))
        }
    }
}

/// One path segment's bytes from `i`, percent-decoded (a `%` without two hex
/// digits is itself), up to the next `/` (which no `%` pair reads past).
struct Decoded<'a> {
    b: &'a [u8],
    i: usize,
}

impl Iterator for Decoded<'_> {
    type Item = u8;

    fn next(&mut self) -> Option<u8> {
        let c = *self.b.get(self.i).filter(|&&c| c != b'/')?;
        let hex = |at: usize| self.b.get(at).and_then(|&c| (c as char).to_digit(16));
        if c == b'%'
            && let (Some(h), Some(l)) = (hex(self.i + 1), hex(self.i + 2))
        {
            self.i += 3;
            return Some((h * 16 + l) as u8);
        }
        self.i += 1;
        Some(c)
    }
}

fn decoded(s: &str) -> Decoded<'_> {
    Decoded {
        b: s.as_bytes(),
        i: 0,
    }
}

/// CSP3 6.7.2.11 "path-part matching": `a` from the policy, `b` the URL's in
/// `nb` segments. Linear in `a`: each of `b`'s segments is read only as far as
/// it matches, so a long URL costs its length once per check, not per source.
fn path_part_match(a: &str, b: &str, nb: usize) -> bool {
    if a.is_empty() || (a == "/" && b.is_empty()) {
        return true;
    }
    let exact = !a.ends_with('/');
    let na = a.split('/').count();
    if na > nb || (exact && na != nb) {
        return false;
    }
    let take = if exact { na } else { na - 1 };
    let mut y = decoded(b);
    for x in a.split('/').take(take) {
        if !decoded(x).eq(y.by_ref()) {
            return false;
        }
        // Past the `/` that ended the segment.
        y.i += 1;
    }
    true
}

/// CSP3 6.7.2.7 "Does url match expression in origin with redirect count"
/// (the count is always 0 here: paths always count).
pub(crate) fn matches(s: &Src, text: &str, u: &U<'_>, o: &Origin) -> bool {
    match *s {
        Src::Star => {
            eq(u.scheme, "http")
                || eq(u.scheme, "https")
                || o.scheme().is_some_and(|os| eq(os, u.scheme))
        }
        Src::Scheme(sp) => scheme_part_match(sp.of(text), u.scheme),
        Src::Host {
            scheme,
            host,
            port,
            path,
        } => {
            let scheme_ok = match scheme {
                Some(sp) => scheme_part_match(sp.of(text), u.scheme),
                None => o.scheme().is_some_and(|os| scheme_part_match(os, u.scheme)),
            };
            scheme_ok
                && !u.host.is_empty()
                && host_part_match(host, text, u)
                && port_part_match(port, u)
                && path.is_none_or(|p| path_part_match(p.of(text), u.path, u.segments))
        }
        Src::SelfKw => self_matches(o, u),
        Src::Nonce(_) | Src::Hash(..) => false,
    }
}

/// The `'self'` step of 6.7.2.7: the same origin, or the same host and port
/// with an upgrade to https or wss (or from http to ws).
fn self_matches(o: &Origin, u: &U<'_>) -> bool {
    let Origin::Tuple { scheme, host, port } = o else {
        return false;
    };
    if u.host.is_empty() || !eq(host, u.host) || *port != u.port {
        return false;
    }
    (u.tuple && eq(scheme, u.scheme))
        || eq(u.scheme, "https")
        || eq(u.scheme, "wss")
        || (scheme == "http" && (eq(u.scheme, "http") || eq(u.scheme, "ws")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_decoding_reads_pairs_only() {
        let d = |s| decoded(s).collect::<alloc::vec::Vec<u8>>();
        assert_eq!(d("a%41b"), b"aAb");
        assert_eq!(d("%zz%4"), b"%zz%4");
        assert_eq!(d("%"), b"%");
        assert_eq!(d("%2f"), b"/");
    }

    #[test]
    fn decoding_stops_at_a_slash() {
        let mut y = decoded("a%2f/b%/c");
        assert!(y.by_ref().eq(*b"a/"));
        assert_eq!(y.i, 4);
        y.i += 1;
        assert!(y.by_ref().eq(*b"b%"));
    }

    #[test]
    fn only_paths_the_url_parser_leaves_are_canonical() {
        for p in [
            "/",
            "/a/b/",
            "/a.b/.c/c./...",
            "/%2e%2e%2f",
            "/a/%2ex",
            "//",
        ] {
            assert!(canonical_path(p), "{p}");
        }
        for p in [
            "", "a/b", ".", "/.", "/..", "/a/./b", "/a/../b", "/%2e", "/%2E/", "/.%2e/", "/%2e./",
            "/%2E%2e", "/a\\b", "/a?b", "/a#b", "/a/..",
        ] {
            assert!(!canonical_path(p), "{p}");
        }
    }

    #[test]
    fn path_matching_takes_the_segments_counted_once() {
        // The count given is the one used: the URL's path is not re-split.
        assert!(path_part_match("/a", "/a", 2));
        assert!(!path_part_match("/a", "/a", 3));
        assert!(path_part_match("/a/", "/a/b", 3));
        assert!(!path_part_match("/a/", "/a/b", 2));
        // Segment by segment, decoded, a segment of the URL read only as far
        // as it matches.
        assert!(path_part_match("/a/b/", "/a/b/c", 4));
        assert!(!path_part_match("/a/b/", "/a/bc/d", 4));
        assert!(!path_part_match("/a/bc/", "/a/b/c", 4));
        assert!(path_part_match("/a%2Fb", "/a%2fb", 2));
    }

    #[test]
    fn ports_stop_past_65535() {
        assert_eq!(port_number("65535"), Some(65535));
        assert_eq!(port_number("65536"), None);
        assert_eq!(port_number("0080"), Some(80));
        assert_eq!(port_number(&"9".repeat(400)), None);
        assert_eq!(port_number(""), None);
        assert_eq!(port_number("+1"), None);
    }

    #[test]
    fn ip_hosts_are_told_from_names() {
        assert_eq!(host_kind("a.test"), Some(false));
        assert_eq!(host_kind("10.0.0.1"), Some(true));
        assert_eq!(host_kind("a.0x1f"), Some(true));
        assert_eq!(host_kind("1.2.3.4."), Some(true));
        assert_eq!(host_kind("[::1]"), Some(true));
        assert_eq!(host_kind("[::1"), None);
        assert_eq!(host_kind("a b"), None);
        assert_eq!(host_kind("a/b"), None);
        assert_eq!(host_kind(""), Some(false));
    }
}
