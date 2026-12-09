//! Content Security Policy, Level 3. See [`PolicyList`].
//!
//! A document's policies come from its `Content-Security-Policy` headers
//! (each may hold several policies, split at commas), its
//! `Content-Security-Policy-Report-Only` headers and its `<meta http-equiv>`
//! elements. Every enforced policy must allow a fetch, an inline script or
//! style, or a frame ancestor; report-only policies are parsed and never
//! enforced, and [`Verdict`] says whether one would have blocked.
//!
//! A URL is four strings, [`Url`]: the scheme, the host as the URL parser
//! leaves it (ASCII), the port (empty for none) and the serialized path with no
//! query or fragment. The caller parses; this crate is not built on webnet.
//!
//! The matching is the standard's: source lists, `*`, schemes with the secure
//! upgrade (`http:` matches `https:`), hosts with a leading `*.`, ports, paths
//! by segment, `'self'` with the scheme upgrade, nonces, hashes, and the
//! fallback lists through `default-src` (with `script-src-elem`,
//! `script-src-attr`, `style-src-elem`, `style-src-attr` and `child-src`
//! honoured on the way, so a narrower one is never skipped), for every fetch
//! directive: scripts, styles, images, connections, frames, workers
//! (`worker-src`, then `child-src` and `script-src`), objects, media, fonts and
//! manifests. Where this crate is stricter, so that nothing it cannot read
//! widens what a policy allows:
//!
//! * A source list that does not match the standard's grammar allows nothing:
//!   `'none'` beside other sources, a token that is no source expression, a
//!   nonce or hash whose value is not base64, any non-ASCII byte. (The standard
//!   ignores `'none'` beside others, skips the bad token, and drops a directive
//!   holding non-ASCII, which falls back to `default-src` or to nothing.)
//!   Unknown keywords such as `'unsafe-eval'` are inert.
//! * A directive name that is not letters, digits and `-` makes its policy
//!   block everything. A well-formed unknown name is ignored.
//! * An enforced value over [`MAX_VALUE`] bytes, a policy with more than
//!   [`MAX_SOURCES`] sources and a list past [`MAX_POLICIES`] policies make the
//!   list block everything ([`Error`] says why); the policies before it in the
//!   same value are kept. A report-only value is dropped instead: the whole of
//!   an over-long one, and from the policy over a cap on in the others (the
//!   ones before it are kept). Report-only policies count toward
//!   [`MAX_POLICIES`] with the enforced ones, so they can push a later enforced
//!   value past it, and the list then blocks everything.
//! * A URL whose parts are not well formed (a non-ASCII host, a bad port, a
//!   control character) matches no source expression, not even `*`; nor does
//!   an http(s), ws(s) or ftp URL whose path the URL parser never leaves (not
//!   from `/`, or with a `\`, `?`, `#`, or a `.` or `..` segment, `%2e`
//!   included), whatever directory a source names. Nor does a `javascript:`
//!   URL: it is script, checked as [`Inline::JavascriptUrl`]. Only a nonce
//!   still allows one, for a script, worker or style, as the standard checks
//!   it before the URL.
//! * `'strict-dynamic'` is recorded, and under it a script or worker fetch is
//!   allowed by a nonce only: the trust it passes to scripts that a script
//!   inserts is the caller's to grant. `'unsafe-hashes'` is not supported, so a
//!   hash never allows an attribute or a `javascript:` URL. Paths are checked
//!   after a redirect too, and a `blob:` URL's origin is opaque to `'self'`.
//! * `sandbox` (from a header: the `<meta>` form drops it and a report-only one
//!   is not enforced) is a flag, [`PolicyList::sandbox`], that the caller must
//!   honour by sandboxing the document as HTML says; none of the checks here
//!   applies it. Its `allow-` keywords are not read, and an enforced value that
//!   could not be read counts as a sandbox.
//!
//! As the standard says, a host-source never matches an IP address, and the
//! `<meta>` form drops `frame-ancestors`. `upgrade-insecure-requests` is a
//! flag; [`PolicyList::upgrade`] rewrites a URL as Fetch does before the check.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod inline;
mod policy;
mod source;

use alloc::vec::Vec;

pub use policy::{Policy, SourceList};
use source::Origin;

/// The longest header or `<meta>` value read.
pub const MAX_VALUE: usize = 64 * 1024;
/// Most policies in one list, enforced and report-only together.
pub const MAX_POLICIES: usize = 32;
/// Most source expressions in one policy.
pub const MAX_SOURCES: usize = 2048;

/// A URL as four strings, compared without regard to ASCII case where the
/// standard says so. `port` is ASCII digits, or empty when the URL has none;
/// `path` is the serialized path with no query or fragment (for a special
/// scheme with a host, from `/` and with no `.` or `..` segment left, as the
/// URL parser leaves it, or the URL matches nothing).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Url<'a> {
    pub scheme: &'a str,
    pub host: &'a str,
    pub port: &'a str,
    pub path: &'a str,
}

impl<'a> Url<'a> {
    pub const fn new(scheme: &'a str, host: &'a str, port: &'a str, path: &'a str) -> Self {
        Self {
            scheme,
            host,
            port,
            path,
        }
    }
}

/// What a URL is fetched or used for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A script element's source (`script-src-elem`, `script-src`,
    /// `default-src`).
    Script,
    /// A style sheet (`style-src-elem`, `style-src`, `default-src`).
    Style,
    /// An image (`img-src`, `default-src`).
    Image,
    /// fetch, XHR, a beacon, an event source or a WebSocket (`connect-src`,
    /// `default-src`). Pass a WebSocket's URL as Fetch sends it, `ws` as
    /// `http` and `wss` as `https`.
    Connect,
    /// A frame's or iframe's document (`frame-src`, `child-src`,
    /// `default-src`).
    Frame,
    /// A dedicated, shared or service worker's script (`worker-src`,
    /// `child-src`, `script-src`, `default-src`). As for [`Kind::Script`], a
    /// nonce counts, and under `'strict-dynamic'` only a nonce allows it.
    /// HTML gives a worker's request no nonce, so under `'strict-dynamic'`
    /// (`script-src 'nonce-abc' 'strict-dynamic' https:`) every worker is
    /// blocked, where CSP3 allows it, as a worker's request is never
    /// parser-inserted. That is stricter for compatibility, not security: as
    /// for a script that a script inserts, that trust is the caller's to
    /// grant.
    Worker,
    /// An `<object>` or `<embed>` (`object-src`, `default-src`).
    Object,
    /// Audio, video or a text track (`media-src`, `default-src`).
    Media,
    /// A font (`font-src`, `default-src`).
    Font,
    /// A web app manifest (`manifest-src`, `default-src`).
    Manifest,
    /// A form's submission (`form-action`; no fallback).
    FormAction,
    /// The document's base URL (`base-uri`; no fallback).
    BaseUri,
}

/// Script or style written into the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inline {
    /// An inline `<script>` element.
    Script,
    /// An inline `<style>` element.
    Style,
    /// An event handler attribute such as `onclick`.
    ScriptAttr,
    /// A `style` attribute.
    StyleAttr,
    /// A navigation to a `javascript:` URL.
    JavascriptUrl,
}

/// Whether a policy is enforced or only reported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disposition {
    Enforce,
    Report,
}

/// The directives this crate reads. Others are ignored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Directive {
    DefaultSrc,
    ScriptSrc,
    ScriptSrcElem,
    ScriptSrcAttr,
    StyleSrc,
    StyleSrcElem,
    StyleSrcAttr,
    ImgSrc,
    ConnectSrc,
    FrameSrc,
    ChildSrc,
    WorkerSrc,
    ObjectSrc,
    MediaSrc,
    FontSrc,
    ManifestSrc,
    FormAction,
    BaseUri,
    FrameAncestors,
    UpgradeInsecureRequests,
    Sandbox,
}

/// Why a value was refused. An enforced one leaves the list blocking
/// everything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Over [`MAX_VALUE`] bytes.
    TooLong,
    /// Over [`MAX_SOURCES`] sources in a policy, or [`MAX_POLICIES`] policies.
    TooMany,
}

/// The answer to a check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verdict {
    /// Every enforced policy allows it.
    pub allowed: bool,
    /// A report-only policy would have blocked it (for a console warning or a
    /// report; it is not blocked for this).
    pub report_only_blocked: bool,
}

/// A document's policies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyList {
    origin: Origin,
    policies: Vec<Policy>,
    blocked: bool,
}

impl PolicyList {
    /// No policies yet, for a document at `document` (its scheme, host and
    /// port are the origin `'self'` stands for; one that is not http, https,
    /// ws, wss or ftp with a host, or not well formed, its path included, is
    /// opaque, and `'self'` matches nothing).
    pub fn new(document: &Url<'_>) -> Self {
        Self {
            origin: Origin::of(document),
            policies: Vec::new(),
            blocked: false,
        }
    }

    /// One `Content-Security-Policy` header's value: policies split at commas.
    pub fn add_header(&mut self, value: &str) -> Result<(), Error> {
        self.add(value, Disposition::Enforce, false)
    }

    /// One `Content-Security-Policy-Report-Only` header's value. These are
    /// never enforced.
    pub fn add_report_only_header(&mut self, value: &str) -> Result<(), Error> {
        self.add(value, Disposition::Report, false)
    }

    /// A `<meta http-equiv="Content-Security-Policy">` element's content: one
    /// policy, enforced, with `frame-ancestors` and `sandbox` dropped. (The
    /// caller checks the element is in `<head>`; a report-only `<meta>` is
    /// ignored by the standard and has no method here.)
    pub fn add_meta(&mut self, content: &str) -> Result<(), Error> {
        self.add(content, Disposition::Enforce, true)
    }

    fn add(&mut self, value: &str, disposition: Disposition, meta: bool) -> Result<(), Error> {
        if value.len() > MAX_VALUE {
            return self.refuse(disposition, Error::TooLong);
        }
        let mut rest = value;
        loop {
            let (one, next) = match (meta, rest.find(',')) {
                (false, Some(i)) => (&rest[..i], Some(&rest[i + 1..])),
                _ => (rest, None),
            };
            match Policy::parse(one, disposition, meta) {
                Ok(None) => {}
                Ok(Some(_)) if self.policies.len() >= MAX_POLICIES => {
                    return self.refuse(disposition, Error::TooMany);
                }
                Ok(Some(p)) => self.policies.push(p),
                Err(e) => return self.refuse(disposition, e),
            }
            match next {
                Some(n) => rest = n,
                None => return Ok(()),
            }
        }
    }

    fn refuse(&mut self, disposition: Disposition, e: Error) -> Result<(), Error> {
        if disposition == Disposition::Enforce {
            self.blocked = true;
        }
        Err(e)
    }

    /// The policies kept, in the order they came.
    pub fn policies(&self) -> &[Policy] {
        &self.policies
    }

    /// An enforced value was refused, so every check is blocked.
    pub fn blocks_everything(&self) -> bool {
        self.blocked
    }

    fn verdict(&self, mut allows: impl FnMut(&Policy) -> bool) -> Verdict {
        let mut v = Verdict {
            allowed: !self.blocked,
            report_only_blocked: false,
        };
        for p in &self.policies {
            match p.disposition() {
                Disposition::Enforce if v.allowed => v.allowed = allows(p),
                Disposition::Report if !v.report_only_blocked => {
                    v.report_only_blocked = !allows(p);
                }
                _ => {}
            }
        }
        v
    }

    /// May `url` be fetched or used as `kind`? `nonce` is the element's nonce
    /// (empty for none); it counts for [`Kind::Script`], [`Kind::Worker`] and
    /// [`Kind::Style`] only. Apply [`PolicyList::upgrade`] first, as Fetch
    /// does.
    pub fn check(&self, kind: Kind, url: &Url<'_>, nonce: &str) -> Verdict {
        let url = source::url(url);
        self.verdict(|p| p.allows(&self.origin, kind, url.as_ref(), nonce))
    }

    /// May this inline script or style run? `nonce` is the element's nonce
    /// (empty for none; the caller gives it only when the element is
    /// nonceable); `text` is the element's text, hashed for the policy's
    /// hashes (for [`Inline::Script`] and [`Inline::Style`] only).
    pub fn check_inline(&self, kind: Inline, nonce: &str, text: &str) -> Verdict {
        let mut digests = inline::Digests::new(text);
        self.verdict(|p| p.allows_inline(kind, nonce, &mut digests))
    }

    /// May this document be framed by these ancestors (their origins as
    /// URLs, the parent first; an opaque one with an empty scheme)? Only the
    /// origin is compared: each ancestor's path is taken as `/`. No ancestors
    /// (a top-level document) is allowed, unless the list blocks everything
    /// ([`PolicyList::blocks_everything`], or a policy whose
    /// [`Policy::blocks_everything`]): then even that is refused, as every
    /// check is.
    pub fn check_ancestors(&self, ancestors: &[Url<'_>]) -> Verdict {
        self.verdict(|p| p.allows_ancestors(&self.origin, ancestors))
    }

    /// Whether the document must be sandboxed: an enforced policy from a
    /// header has `sandbox`, or an enforced value could not be read (the list
    /// blocks everything, or a policy does), as it might have held one. The
    /// caller applies it, as HTML's sandboxing does; no check here does.
    /// Its `allow-` keywords are not read: a caller that does not read them
    /// from the header itself sets every sandboxing flag. Read it once the
    /// headers are added and before any `<meta>` is: HTML sets a document's
    /// sandboxing from its response's headers, and a `<meta>` that cannot be
    /// read sets this too, though a `<meta>` never sandboxes.
    pub fn sandbox(&self) -> bool {
        self.blocked
            || self.policies.iter().any(|p| {
                p.disposition() == Disposition::Enforce && (p.sandbox() || p.blocks_everything())
            })
    }

    /// Whether an enforced policy has `upgrade-insecure-requests`.
    pub fn upgrade_insecure_requests(&self) -> bool {
        self.policies
            .iter()
            .any(|p| p.disposition() == Disposition::Enforce && p.upgrade_insecure_requests())
    }

    /// `url` as Fetch sends it: under `upgrade-insecure-requests`, `http` is
    /// `https` and `ws` is `wss`, and a port of 80 (the old default) is dropped
    /// for the new default. Otherwise `url` unchanged.
    pub fn upgrade<'u>(&self, url: Url<'u>) -> Url<'u> {
        if !self.upgrade_insecure_requests() {
            return url;
        }
        let scheme = if url.scheme.eq_ignore_ascii_case("http") {
            "https"
        } else if url.scheme.eq_ignore_ascii_case("ws") {
            "wss"
        } else {
            return url;
        };
        let port = match source::port_number(url.port) {
            Some(80) => "",
            _ => url.port,
        };
        Url {
            scheme,
            port,
            ..url
        }
    }
}
