//! The Referrer-Policy header and the `Referer` value (W3C Referrer Policy).
//!
//! [`parse`] reads the header: the last token that names a policy wins and
//! every other token is ignored (section 8.1, "parse a referrer policy from a
//! Referrer-Policy header"). [`referer`] computes what a request may send for a
//! document URL, a target URL and a policy (section 3.2, "determine request's
//! Referrer", with "strip url for use as a referrer" from 8.3).
//!
//! Always: a user name, password and fragment are removed; a URL longer than
//! 4096 bytes is cut to its origin (3.2 step 6); a source that is not an
//! `http`, `https`, `ws` or `wss` URL (`data:`, `about:blank`, `blob:`, `file:`,
//! one that does not parse) sends nothing, and so does a target that is not one.
//! That is narrower than the spec for `file:` and `ftp:` sources, on purpose: no
//! `Referer` is better than a local path or an unreadable origin in one.
//!
//! A "downgrade" is the spec's: the source is a potentially trustworthy URL
//! (`https`, `wss`, or a loopback host) and the target is not (8.3, "is
//! potentially trustworthy"). `https` to `http` is one; so is
//! `http://localhost` to `http://example.com`.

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
    /// `strict-origin-when-cross-origin` (section 8.1, "default referrer policy").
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
    value
        .split(',')
        .filter_map(|t| Policy::from_token(t.trim_matches(|c: char| c.is_ascii_whitespace())))
        .next_back()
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
    let full = full_url(source, &src);
    let full = if full.len() > MAX_REFERER {
        origin_only(&src)
    } else {
        full
    };
    let origin = origin_only(&src);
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
fn full_url(raw: &str, u: &ParsedUrl) -> String {
    let mut s = u.origin.serialize();
    // `readable` ensured `scheme://authority...`; the tail starts after the authority.
    let after = raw.split_once("//").map_or("", |(_, rest)| rest);
    let end = after.find(['/', '?', '#']).unwrap_or(after.len());
    let tail = &after[end..];
    let tail = &tail[..tail.find('#').unwrap_or(tail.len())];
    if !tail.starts_with('/') {
        s.push('/');
    }
    s.push_str(tail);
    s
}

/// Whether the URL is potentially trustworthy (Secure Contexts, "is url
/// potentially trustworthy"): a secure scheme, or a loopback host.
fn trustworthy(u: &ParsedUrl) -> bool {
    matches!(u.scheme.as_str(), "https" | "wss") || loopback(&u.host)
}

fn loopback(host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host);
    if host == "localhost" || host.ends_with(".localhost") {
        return true;
    }
    if let Some(v6) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        return v6.parse::<Ipv6Addr>().is_ok_and(|a| a.is_loopback());
    }
    host.parse::<Ipv4Addr>().is_ok_and(|a| a.is_loopback())
}
