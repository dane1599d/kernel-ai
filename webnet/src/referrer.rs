//! The Referrer-Policy header and the `Referer` value (W3C Referrer Policy).
//!
//! [`parse`] reads the header: the last token that names a policy wins and
//! every other token is ignored (section 8.1, "parse a referrer policy from a
//! Referrer-Policy header"). [`referer`] computes what a request may send for a
//! document URL, a target URL and a policy (section 8.3, "determine request's
//! Referrer", with "strip url for use as a referrer" from 8.4).
//!
//! Always: a user name, password and fragment are removed; a URL whose
//! serialization is longer than 4096 bytes is cut to its origin (8.3 step 6); a
//! source that is not an `http`, `https`, `ws` or `wss` URL (`data:`,
//! `about:blank`, `blob:`, `file:`, one that does not parse, or one over
//! [`crate::origin::MAX_URL`] bytes) sends nothing, and so does a target that is
//! not one. That is narrower than the spec for `file:`, `ftp:` and over-long
//! sources, on purpose: no `Referer` is better than a local path or an
//! unreadable origin in one. A WebSocket handshake does not call [`referer`]:
//! its request has the `no-referrer` policy, so `ws` and `wss` are read here
//! only so that a caller that asks gets the answer for them.
//!
//! The path and query are sent as written only when the URL standard would
//! serialize them unchanged. A URL with a dot segment (`..`, `%2e`), a byte its
//! percent-encode set would encode (`<`, `>`, `"`, `^`, a back tick, `{`, `}` in a
//! path, `'` in a query, anything not ASCII) sends its origin only: this crate
//! does not rewrite a URL, and the length cut needs the serialized length.
//!
//! A "downgrade" is the spec's, with one narrowing: the source is potentially
//! trustworthy (`https`, `wss`, or a loopback address literal) and the target is
//! not (Secure Contexts, "is url potentially trustworthy"). A name such as
//! `localhost` or `x.localhost` is not trusted, because webnet cannot know how a
//! name resolves; an address is loopback only as written, `127.0.0.0/8` or
//! `[::1]`, as kaiauth's `Origin::is_loopback` has it. So `127.1`,
//! `0x7f.0.0.1`, `2130706433` and `127.0.0.1.` are not loopback, and a request
//! from or to one is judged as to any other http host.

use crate::headers::Headers;
use crate::origin::{Origin, ParsedUrl, parse_url, same_origin};
use alloc::string::String;
use core::net::{Ipv4Addr, Ipv6Addr};

/// Longest `Referer` value sent as a full URL; a longer one is cut to the origin.
pub const MAX_REFERER: usize = 4096;

/// A referrer policy (section 3, "referrer policy"). The empty string, which
/// means "use the default", is not a value here: it is `None` from [`parse`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    NoReferrer,
    NoReferrerWhenDowngrade,
    SameOrigin,
    Origin,
    StrictOrigin,
    OriginWhenCrossOrigin,
    StrictOriginWhenCrossOrigin,
    UnsafeUrl,
}

impl Default for Policy {
    /// `strict-origin-when-cross-origin` (section 3, "default referrer policy").
    fn default() -> Policy {
        Policy::StrictOriginWhenCrossOrigin
    }
}

impl Policy {
    /// The policy a token names, ASCII case-insensitively, or none.
    pub fn from_token(token: &str) -> Option<Policy> {
        const ALL: [(&str, Policy); 8] = [
            ("no-referrer", Policy::NoReferrer),
            (
                "no-referrer-when-downgrade",
                Policy::NoReferrerWhenDowngrade,
            ),
            ("same-origin", Policy::SameOrigin),
            ("origin", Policy::Origin),
            ("strict-origin", Policy::StrictOrigin),
            ("origin-when-cross-origin", Policy::OriginWhenCrossOrigin),
            (
                "strict-origin-when-cross-origin",
                Policy::StrictOriginWhenCrossOrigin,
            ),
            ("unsafe-url", Policy::UnsafeUrl),
        ];
        ALL.iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(token))
            .map(|&(_, p)| p)
    }
}

/// The policy a `Referrer-Policy` value sets: it is split at commas, each token
/// has ASCII whitespace trimmed, and the last one that names a policy wins.
/// An empty value, an unknown token or only unknown tokens give none, and the
/// caller keeps the policy it had (the default, or the one the page set before).
pub fn parse(value: &str) -> Option<Policy> {
    // `split_list` would do, but it refuses more than 128 members, and a token
    // after the 128th must still win; this is the same split in one pass.
    let (mut found, mut start, mut quoted, mut escaped) = (None, 0, false, false);
    let mut take = |token: &str| {
        let token = token.trim_matches(|c: char| c.is_ascii_whitespace());
        found = Policy::from_token(token).or(found);
    };
    for (i, &b) in value.as_bytes().iter().enumerate() {
        match (quoted, escaped, b) {
            (true, true, _) => escaped = false,
            (true, false, b'\\') => escaped = true,
            (true, false, b'"') => quoted = false,
            (true, false, _) => {}
            (false, _, b'"') => quoted = true,
            (false, _, b',') => {
                take(&value[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    take(&value[start..]);
    found
}

/// The policy the response's `Referrer-Policy` headers set (several are joined
/// as one list, section 8.1), or none.
pub fn from_headers(headers: &Headers) -> Option<Policy> {
    parse(&headers.combined("referrer-policy")?)
}

/// The `Referer` to send from the document at `source` to `target`, or none.
pub fn referer(policy: Policy, source: &str, target: &str) -> Option<String> {
    let src = readable(source)?;
    let dst = readable(target)?;
    let origin = origin_only(&src);
    let full = full_url(source, &src).filter(|f| f.len() <= MAX_REFERER);
    let full = full.unwrap_or_else(|| origin.clone());
    let same = same_origin(&src.origin, &dst.origin);
    let downgrade = trustworthy(&src) && !trustworthy(&dst);
    match policy {
        Policy::NoReferrer => None,
        Policy::UnsafeUrl => Some(full),
        Policy::Origin => Some(origin),
        Policy::SameOrigin => same.then_some(full),
        Policy::StrictOrigin => (!downgrade).then_some(origin),
        Policy::OriginWhenCrossOrigin => Some(if same { full } else { origin }),
        Policy::StrictOriginWhenCrossOrigin => {
            if same {
                Some(full)
            } else {
                (!downgrade).then_some(origin)
            }
        }
        Policy::NoReferrerWhenDowngrade => (!downgrade).then_some(full),
    }
}

/// `url` parsed, when it is one with a tuple origin (so a network URL).
fn readable(url: &str) -> Option<ParsedUrl> {
    parse_url(url).filter(|u| matches!(u.origin, Origin::Tuple { .. }))
}

/// The origin with a `/` path, which is how an origin-only referrer serializes.
fn origin_only(u: &ParsedUrl) -> String {
    let mut s = u.origin.serialize();
    s.push('/');
    s
}

/// The URL as the spec strips it: no user name, password or fragment, the
/// query kept, the origin in its serialized form (a default port is dropped).
/// None when the path or query is not already as the URL standard writes it.
fn full_url(raw: &str, u: &ParsedUrl) -> Option<String> {
    let mut s = u.origin.serialize();
    // `readable` ensured `scheme://authority...`; the tail starts after the authority.
    let after = raw.split_once("//").map_or("", |(_, rest)| rest);
    let end = after.find(['/', '?', '#']).unwrap_or(after.len());
    let tail = &after[end..];
    let tail = &tail[..tail.find('#').unwrap_or(tail.len())];
    let (path, query) = match tail.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (tail, None),
    };
    // Path percent-encode set (URL standard): C0 controls, space, `"`, `#`, `<`,
    // `>`, `?`, `^`, a back tick, `{`, `}`, and everything above `~` (the current
    // Standard; `weburl` has `^` in its path set too). The query set
    // is the C0 set with space, `"`, `#`, `<`, `>`, and `'` for a special scheme.
    // Controls, space, `#` and `?` cannot reach here.
    let bad_path =
        |b: u8| !b.is_ascii() || matches!(b, b'"' | b'<' | b'>' | b'^' | b'`' | b'{' | b'}');
    let bad_query = |b: u8| !b.is_ascii() || matches!(b, b'"' | b'<' | b'>' | b'\'');
    if path.bytes().any(bad_path)
        || query.is_some_and(|q| q.bytes().any(bad_query))
        || path.split('/').any(dot_segment)
    {
        return None;
    }
    if path.is_empty() {
        s.push('/');
    }
    s.push_str(path);
    if let Some(q) = query {
        s.push('?');
        s.push_str(q);
    }
    Some(s)
}

/// A single-dot or double-dot path segment, with `%2e` for either dot in any case.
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

/// Whether the URL is potentially trustworthy (Secure Contexts, "is url
/// potentially trustworthy"): a secure scheme, or a loopback host.
fn trustworthy(u: &ParsedUrl) -> bool {
    matches!(u.scheme.as_str(), "https" | "wss") || loopback(&u.host)
}

/// A loopback address literal as written: `127.0.0.0/8` or `[::1]`. No name,
/// no dot stripped, no short or zero-padded form (`Ipv4Addr` refuses those).
fn loopback(host: &str) -> bool {
    match host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        Some(v6) => v6
            .parse::<Ipv6Addr>()
            .is_ok_and(|a| a == Ipv6Addr::LOCALHOST),
        None => host.parse::<Ipv4Addr>().is_ok_and(|a| a.octets()[0] == 127),
    }
}
