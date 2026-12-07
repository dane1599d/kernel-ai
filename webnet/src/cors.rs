//! The Fetch standard's cross-origin rules (fetch.spec.whatwg.org), as logic
//! with no network: the request's mode and credentials, response tainting
//! (4.1 "main fetch"), the CORS check (4.9), the redirect rules (4.4), the
//! cross-origin resource policy check (3.? "Cross-Origin-Resource-Policy
//! check", HTML's header), and the filtered responses a page may read (3.1.4
//! "filtered response").
//!
//! The whole of it comes down to two calls: [`Request::redirect`], which judges
//! each hop of a redirect chain and moves the request along it, and [`finish`],
//! which takes the response that came back and returns what the requesting page
//! may see of it, or a refusal. Both judge by the request's *current* URL and by
//! a tainting that only ever gets stricter, so a request redirected out of its
//! origin is never read as if it had stayed. An opaque response is the unit variant [`Filtered::Opaque`]: it has
//! no field that could hold a header or a body, status 0, and nothing here can
//! make one hold them. A CORS response is made only after the CORS check.
//!
//! [`preflight`] has the part for requests that must ask first.

mod location;
pub mod preflight;

pub use location::resolve_location;

use crate::headers::{self, Headers};
use crate::origin::{self, Origin};
use alloc::string::String;
use alloc::vec::Vec;

/// A request's mode (Fetch 2.2.5, "mode"). `websocket` is not modelled.
/// `Navigate` is the browser's own: a page cannot make one ([`Request::new`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    SameOrigin,
    NoCors,
    Cors,
    Navigate,
}

/// A request's credentials mode (Fetch 2.2.5, "credentials mode").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Credentials {
    Omit,
    SameOrigin,
    Include,
}

/// Response tainting (Fetch 2.2.5, "response tainting").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tainting {
    Basic,
    Cors,
    Opaque,
}

/// Why a fetch ended in a network error, or a request was not made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// A method that may not be used: `CONNECT`, `TRACE`, `TRACK` (2.2.1
    /// "forbidden method"), or not a token.
    Method,
    /// A request header the page may not set (2.2.2 "forbidden request-header").
    ForbiddenHeader,
    /// A header line that does not parse.
    Header,
    /// A URL this crate cannot read, or a scheme other than http and https, or a
    /// `Location` that is not a plain URL reference.
    Url,
    /// A URL with a user name or password (Request constructor, 5.4).
    UrlCredentials,
    /// Mode `same-origin` and a URL of another origin (4.1, main fetch), at the
    /// first URL or after a redirect.
    SameOriginOnly,
    /// Mode `no-cors` with a method that is not `GET`, `HEAD` or `POST`.
    NoCorsMethod,
    /// A page asked for mode `navigate` (5.4), or a navigation was asked for a
    /// page's answer ([`finish`]).
    Navigation,
    /// The CORS check failed (4.9), on the response or on a redirect's.
    CorsCheck,
    /// The preflight failed (4.8).
    Preflight,
    /// A redirect from a request of a secure page (an `https` origin) to an
    /// `http` URL: refused here as mixed content, with no loopback exception.
    Downgrade,
    /// A redirect to a URL with a user name or password from a cross-origin
    /// request (4.4, HTTP-redirect fetch).
    RedirectCredentials,
    /// More than 20 redirects (4.4).
    TooManyRedirects,
    /// Blocked by `Cross-Origin-Resource-Policy` (CORP check).
    ResourcePolicy,
}

/// What a request is, as the page made it (Fetch 2.2.5), and where a redirect
/// chain has taken it: the page's own origin, the list of URLs it has been to,
/// its mode and credentials mode, the header lines it carries, its response
/// tainting and whether its origin has been tainted (4.4).
#[derive(Clone, Debug)]
pub struct Request {
    method: String,
    urls: Vec<String>,
    origin: Origin,
    mode: Mode,
    credentials: Credentials,
    headers: Headers,
    tainting: Tainting,
    tainted_origin: bool,
    redirects: u8,
    secure_context: bool,
}

/// Most redirects a request follows (Fetch 4.4: 20).
pub const MAX_REDIRECTS: u8 = 20;

/// Fetch 2.2.1: `CONNECT`, `TRACE` and `TRACK` are never sent by a page.
fn forbidden_method(m: &str) -> bool {
    ["CONNECT", "TRACE", "TRACK"]
        .iter()
        .any(|f| m.eq_ignore_ascii_case(f))
}

/// Fetch 2.2.1 "normalize a method": these six are uppercased, any other method
/// is kept as written (it is case sensitive).
fn normalize_method(m: &str) -> String {
    for known in ["DELETE", "GET", "HEAD", "OPTIONS", "POST", "PUT"] {
        if m.eq_ignore_ascii_case(known) {
            return known.into();
        }
    }
    m.into()
}

/// Fetch 2.2.2 "forbidden request-header": names a page may not set, because the
/// user agent alone is trusted with them, those beginning `proxy-` or `sec-`, and
/// the method-override headers when they ask for a forbidden method.
pub fn is_forbidden_request_header(name: &str, value: &str) -> bool {
    let n = name.to_ascii_lowercase();
    if matches!(
        n.as_str(),
        "accept-charset"
            | "accept-encoding"
            | "access-control-request-headers"
            | "access-control-request-method"
            | "connection"
            | "content-length"
            | "cookie"
            | "cookie2"
            | "date"
            | "dnt"
            | "expect"
            | "host"
            | "keep-alive"
            | "origin"
            | "referer"
            | "set-cookie"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "via"
    ) || n.starts_with("proxy-")
        || n.starts_with("sec-")
    {
        return true;
    }
    matches!(
        n.as_str(),
        "x-http-method" | "x-http-method-override" | "x-method-override"
    ) && headers::split_list(value).is_none_or(|ms| ms.iter().any(|m| forbidden_method(m)))
}

/// Fetch 2.2.2 and 5.4: a `no-cors` request's header list ("request-no-cors"
/// guard) takes only the four CORS-safelisted names that are no-CORS safe, each
/// with a safelisted value; any other line is not added.
fn no_cors_header(name: &str, value: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "accept" | "accept-language" | "content-language" | "content-type"
    ) && preflight::is_safelisted_header(name, value)
}

impl Request {
    /// A request from the page at `origin`. The method, the URL, the mode and
    /// each header line are checked as the Request constructor does (Fetch 5.4):
    /// a forbidden method or header, a URL with credentials, a URL that is not
    /// http(s), mode `navigate` and `no-cors` with a method that is not
    /// safelisted are refused; under `no-cors` the lines that are not
    /// no-CORS-safelisted are left out, as the "request-no-cors" guard does.
    ///
    /// The first URL is the page's own to have made safe: an `http` URL from an
    /// `https` page is the caller's mixed-content rule (and HSTS, which turns
    /// one to a known host into `https`) to apply before the request is made;
    /// only a redirect's hop is judged here ([`Request::redirect`]). A page is
    /// taken to be a secure context if its origin is `https`; a page whose
    /// origin is opaque (a sandboxed frame) is not, unless the caller says so with
    /// [`Request::with_secure_context`].
    pub fn new(
        origin: Origin,
        method: &str,
        url: &str,
        mode: Mode,
        credentials: Credentials,
        header_lines: &[(&str, &str)],
    ) -> Result<Self, Refusal> {
        if mode == Mode::Navigate {
            return Err(Refusal::Navigation);
        }
        if !headers::is_token(method) || forbidden_method(method) {
            return Err(Refusal::Method);
        }
        let method = normalize_method(method);
        check_url(url)?;
        if mode == Mode::NoCors && !preflight::is_safelisted_method(&method) {
            return Err(Refusal::NoCorsMethod);
        }
        let secure_context = matches!(&origin, Origin::Tuple { scheme, .. } if scheme == "https");
        let mut headers = Headers::new();
        for (n, v) in header_lines {
            if is_forbidden_request_header(n, v) {
                return Err(Refusal::ForbiddenHeader);
            }
            if mode != Mode::NoCors {
                headers.push(n, v).map_err(|_| Refusal::Header)?;
            }
        }
        if mode == Mode::NoCors {
            // The guard judges a name's lines as the one value they combine to
            // (Headers' append combines them): two `Accept` lines that are each
            // short can together pass the length bound, and one that is unsafe
            // spoils the lot.
            let mut seen: Vec<String> = Vec::new();
            for (n, _) in header_lines {
                let name = n.to_ascii_lowercase();
                if seen.contains(&name) {
                    continue;
                }
                seen.push(name.clone());
                let values = header_lines
                    .iter()
                    .filter(|(m, _)| m.eq_ignore_ascii_case(&name));
                let combined = values
                    .map(|(_, v)| v.trim_matches([' ', '\t']))
                    .collect::<Vec<_>>()
                    .join(", ");
                if no_cors_header(&name, &combined) {
                    headers
                        .push(&name, &combined)
                        .map_err(|_| Refusal::Header)?;
                }
            }
        }
        let mut req = Self {
            method,
            urls: alloc::vec![url.into()],
            origin,
            mode,
            credentials,
            headers,
            tainting: Tainting::Basic,
            tainted_origin: false,
            redirects: 0,
            secure_context,
        };
        req.retaint()?;
        Ok(req)
    }

    /// The browser's own navigation to `url` (mode `navigate`: Fetch 4.1 says
    /// its response is `basic`, because it is the browser's to show and no page's
    /// to read). It has no page origin, no credentials mode that a page chose and
    /// no header a page set, and [`finish`] refuses it: only [`finish_navigation`]
    /// takes its response, which is not a [`Filtered`].
    pub fn navigation(method: &str, url: &str) -> Result<Self, Refusal> {
        if !headers::is_token(method) || forbidden_method(method) {
            return Err(Refusal::Method);
        }
        check_url(url)?;
        Ok(Self {
            method: normalize_method(method),
            urls: alloc::vec![url.into()],
            origin: Origin::Opaque,
            mode: Mode::Navigate,
            credentials: Credentials::Include,
            headers: Headers::new(),
            tainting: Tainting::Basic,
            tainted_origin: false,
            redirects: 0,
            secure_context: false,
        })
    }

    /// Says whether the page is a secure context, when its origin cannot (an
    /// opaque one). A hop to `http` from a secure context is refused.
    pub fn with_secure_context(mut self, secure: bool) -> Self {
        self.secure_context = secure;
        self
    }

    pub fn method(&self) -> &str {
        &self.method
    }

    /// The URL the request is at now: the last of [`Request::urls`].
    pub fn url(&self) -> &str {
        self.urls.last().map_or("", String::as_str)
    }

    /// Every URL the request has been to, the first being the page's.
    pub fn urls(&self) -> &[String] {
        &self.urls
    }

    pub fn origin(&self) -> &Origin {
        &self.origin
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn credentials(&self) -> Credentials {
        self.credentials
    }

    pub fn headers(&self) -> &Headers {
        &self.headers
    }

    /// Fetch 2.2.5, "response tainting": `basic` while every URL has been of
    /// the page's own origin, and once `cors` or `opaque` it stays so (4.1,
    /// main fetch: the same-origin case applies only while it is `basic`).
    pub fn tainting(&self) -> Tainting {
        self.tainting
    }

    /// Fetch 4.4 "tainted origin flag": the request has been through another
    /// origin after leaving its own; its origin is `null` from then on.
    pub fn tainted_origin(&self) -> bool {
        self.tainted_origin
    }

    /// The origin the checks and the `Origin` header use: the page's, or opaque
    /// once tainted.
    pub(crate) fn serialized_origin(&self) -> Origin {
        if self.tainted_origin {
            Origin::Opaque
        } else {
            self.origin.clone()
        }
    }

    /// Fetch 4.1, main fetch, for the URL the request is at: a navigation and a
    /// request at its own origin keep the tainting they have (`basic` unless an
    /// earlier hop made it stricter); otherwise `same-origin`
    /// is a network error, `no-cors` is `opaque` and `cors` is `cors`.
    fn retaint(&mut self) -> Result<(), Refusal> {
        let here = Origin::of(self.url());
        // Nothing here ever sets `basic` again, so the tainting only gets stricter.
        if self.mode == Mode::Navigate || origin::same_origin(&self.origin, &here) {
            return Ok(());
        }
        match self.mode {
            Mode::SameOrigin => return Err(Refusal::SameOriginOnly),
            Mode::NoCors => self.tainting = Tainting::Opaque,
            Mode::Cors => self.tainting = Tainting::Cors,
            Mode::Navigate => {}
        }
        Ok(())
    }

    /// Fetch 3.2 "append a request `Origin` header": sent for a `cors` request
    /// and for any method but `GET` and `HEAD`; `null` when the origin is opaque
    /// or tainted.
    pub fn origin_header(&self) -> Option<String> {
        if self.mode == Mode::Navigate {
            return None;
        }
        if self.tainting != Tainting::Cors && matches!(self.method.as_str(), "GET" | "HEAD") {
            return None;
        }
        Some(self.serialized_origin().serialize())
    }

    /// Fetch 4.4, HTTP-redirect fetch, for the response `status` and `resp` to
    /// the request at its current URL. The steps, in order:
    /// - a `cors`-tainted request's response, a redirect included, must pass the
    ///   CORS check, with the request's origin `null` once it is tainted (HTTP
    ///   fetch);
    /// - a status that is not a redirect, or has no `Location`, ends it: `Final`;
    /// - the `Location` is read as a plain URL reference ([`resolve_location`]),
    ///   of http(s), and at most [`MAX_REDIRECTS`] hops are made;
    /// - steps 8 and 9: a `cors` request, or one tainted `cors`, is refused a
    ///   target with a user name or password if it is of another origin than the
    ///   page's (the second, always);
    /// - a 301 or 302 to a `POST`, and a 303 to anything but `GET` and `HEAD`,
    ///   become a `GET` without the body's headers;
    /// - step 14: `Authorization` goes when the target is another origin than
    ///   the current URL;
    /// - step 15: the origin is tainted when the target is another origin than
    ///   the current URL and the current URL is not the page's own origin;
    /// - a hop from an `https` page to an `http` URL is [`Refusal::Downgrade`]:
    ///   (or from a page the caller says is a secure context, whatever its
    ///   origin): a server's say-so does not take a secure context to a plain one. HSTS
    ///   is the caller's: it applies [`crate::hsts::upgrade_url`] to the first
    ///   URL and to each target *before* following, which turns an `http` hop
    ///   to a known host into `https`; this method sees only what it is given;
    /// - the request is changed only when every step passes;
    /// - the URL is added and the tainting is judged again for it (4.1).
    pub fn redirect(&mut self, status: u16, resp: &Headers) -> Result<Hop, Refusal> {
        // Every check is made on a copy and the request is replaced only when
        // all pass: a caller that ignores an `Err` is left a request that is as
        // it was, never half way to a URL it was refused.
        let mut next = self.clone();
        let hop = next.redirect_inner(status, resp)?;
        *self = next;
        Ok(hop)
    }

    fn redirect_inner(&mut self, status: u16, resp: &Headers) -> Result<Hop, Refusal> {
        // HTTP fetch: an opaque request's response is held to the resource
        // policy at every hop, a redirect's included.
        if self.tainting == Tainting::Opaque {
            resource_policy_check(&self.serialized_origin(), self.url(), resp)?;
        }
        if self.tainting == Tainting::Cors {
            cors_check(&self.serialized_origin(), self.credentials, resp)?;
        }
        if !matches!(status, 301 | 302 | 303 | 307 | 308) {
            return Ok(Hop::Final);
        }
        let mut lines = resp.get_all("location");
        let Some(location) = lines.next() else {
            return Ok(Hop::Final);
        };
        if lines.next().is_some() {
            return Err(Refusal::Url);
        }
        let target = resolve_location(self.url(), location)?;
        let to = origin::parse_url(&target).ok_or(Refusal::Url)?;
        if !matches!(to.scheme.as_str(), "http" | "https") {
            return Err(Refusal::Url);
        }
        if to.scheme == "http" && self.secure_context {
            return Err(Refusal::Downgrade);
        }
        if self.redirects >= MAX_REDIRECTS {
            return Err(Refusal::TooManyRedirects);
        }
        if to.has_credentials
            && ((self.mode == Mode::Cors && !origin::same_origin(&self.origin, &to.origin))
                || self.tainting == Tainting::Cors)
        {
            return Err(Refusal::RedirectCredentials);
        }
        self.redirects += 1;
        if (matches!(status, 301 | 302) && self.method == "POST")
            || (status == 303 && !matches!(self.method.as_str(), "GET" | "HEAD"))
        {
            self.method = "GET".into();
            for name in [
                "content-encoding",
                "content-language",
                "content-location",
                "content-type",
            ] {
                self.headers.remove(name);
            }
        }
        let here = Origin::of(self.url());
        if !origin::same_origin(&here, &to.origin) {
            self.headers.remove("authorization");
            if !origin::same_origin(&self.origin, &here) {
                self.tainted_origin = true;
            }
        }
        self.urls.push(target);
        self.retaint()?;
        Ok(Hop::Followed)
    }
}

/// What [`Request::redirect`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hop {
    /// Not a redirect: the response is the answer.
    Final,
    /// The request is now at the `Location`: send it again.
    Followed,
}

/// A URL the request may be made to: readable, http(s), no user name or password.
fn check_url(url: &str) -> Result<(), Refusal> {
    let parsed = origin::parse_url(url).ok_or(Refusal::Url)?;
    if !matches!(parsed.scheme.as_str(), "http" | "https") {
        return Err(Refusal::Url);
    }
    if parsed.has_credentials {
        return Err(Refusal::UrlCredentials);
    }
    Ok(())
}

/// Fetch 3.2.5 "extract header values", for a field that is one value: the
/// line itself, none when the field is absent, and a failure when there is more
/// than one line. The value is compared as it is, not split at commas: a list,
/// or a trailing comma, is not the one origin or `true` the check wants.
fn single<'a>(h: &'a Headers, name: &'a str) -> Result<Option<&'a str>, Refusal> {
    let mut lines = h.get_all(name);
    let first = lines.next();
    if lines.next().is_some() {
        return Err(Refusal::CorsCheck);
    }
    Ok(first)
}

/// Fetch 4.9 "CORS check": the response's `Access-Control-Allow-Origin` must
/// name the request's origin, or be `*` when credentials are not included, and
/// with credentials included `Access-Control-Allow-Credentials` must be `true`
/// (exactly, and case sensitively). A missing or repeated
/// `Access-Control-Allow-Origin`, or one that is a list, fails. An opaque origin,
/// a page's own or a tainted request's (4.4), serializes as `null`, which a
/// server may allow by name.
pub fn cors_check(
    origin: &Origin,
    credentials: Credentials,
    resp: &Headers,
) -> Result<(), Refusal> {
    let Some(allowed) = single(resp, "access-control-allow-origin")? else {
        return Err(Refusal::CorsCheck);
    };
    if allowed == "*" && credentials != Credentials::Include {
        return Ok(());
    }
    if allowed != origin.serialize() {
        return Err(Refusal::CorsCheck);
    }
    if credentials != Credentials::Include {
        return Ok(());
    }
    match single(resp, "access-control-allow-credentials")? {
        Some("true") => Ok(()),
        _ => Err(Refusal::CorsCheck),
    }
}

/// Header names a page never reads from a response (Fetch 2.2.6 "forbidden
/// response-header name").
fn forbidden_response_header(name: &str) -> bool {
    name.eq_ignore_ascii_case("set-cookie") || name.eq_ignore_ascii_case("set-cookie2")
}

/// Fetch 2.2.6 "CORS-safelisted response-header name".
fn safelisted_response_header(name: &str) -> bool {
    matches!(
        name,
        "cache-control"
            | "content-language"
            | "content-length"
            | "content-type"
            | "expires"
            | "last-modified"
            | "pragma"
    )
}

/// What a page may read of a response that was neither opaque nor refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exposed {
    status: u16,
    headers: Headers,
    body: Vec<u8>,
}

impl Exposed {
    pub fn status(&self) -> u16 {
        self.status
    }

    pub fn headers(&self) -> &Headers {
        &self.headers
    }

    pub fn body(&self) -> &[u8] {
        &self.body
    }
}

/// A filtered response (Fetch 3.1.4): what a page is given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Filtered {
    /// Same origin: every header but the forbidden response-header names.
    Basic(Exposed),
    /// Cross-origin with the CORS check passed: the safelisted headers and the
    /// ones `Access-Control-Expose-Headers` names (all of them, for `*`, when
    /// credentials are not included), never a forbidden one.
    Cors(Exposed),
    /// Cross-origin `no-cors`: status 0, no headers, no body. Not a struct, so
    /// there is nowhere for either to be.
    Opaque,
}

impl Filtered {
    /// 0 for an opaque response (3.1.4: its status is 0).
    pub fn status(&self) -> u16 {
        match self {
            Filtered::Basic(e) | Filtered::Cors(e) => e.status,
            Filtered::Opaque => 0,
        }
    }

    /// The first line named `name`, none for an opaque response.
    pub fn header(&self, name: &str) -> Option<&str> {
        match self {
            Filtered::Basic(e) | Filtered::Cors(e) => e.headers.first(name),
            Filtered::Opaque => None,
        }
    }

    /// Every header line a page may read: none for an opaque response.
    pub fn headers(&self) -> Option<&Headers> {
        match self {
            Filtered::Basic(e) | Filtered::Cors(e) => Some(&e.headers),
            Filtered::Opaque => None,
        }
    }

    /// The body: none for an opaque response.
    pub fn body(&self) -> Option<&[u8]> {
        match self {
            Filtered::Basic(e) | Filtered::Cors(e) => Some(&e.body),
            Filtered::Opaque => None,
        }
    }
}

/// The names `Access-Control-Expose-Headers` lets a page read (Fetch 3.1.4
/// "CORS-exposed header-name list" and the `*` rule): `all` for `*` when
/// credentials are not included, which is then a literal name otherwise.
fn exposed_names(resp: &Headers, credentials: Credentials) -> Result<(bool, Vec<String>), Refusal> {
    let mut names = Vec::new();
    let mut all = false;
    for line in resp.get_all("access-control-expose-headers") {
        // Too long a list is not read short: no page gets a response whose
        // exposed names were cut off.
        for m in headers::split_list(line).ok_or(Refusal::CorsCheck)? {
            if m == "*" && credentials != Credentials::Include {
                all = true;
            } else if headers::is_token(m) {
                names.push(m.to_ascii_lowercase());
            }
        }
    }
    Ok((all, names))
}

/// Fetch 3.1.4 and 4.1: what the page may see of `status`, `resp` and `body`,
/// the answer to `req`, or the refusal.
///
/// - Same origin (or a navigation): `basic`.
/// - Another origin and mode `cors`: the CORS check must pass, and the result is
///   the CORS-filtered response.
/// - Another origin and mode `no-cors`: the cross-origin resource policy check
///   must pass, and the result is opaque: `resp` and `body` are dropped here.
pub fn finish(
    req: &Request,
    status: u16,
    resp: Headers,
    body: Vec<u8>,
) -> Result<Filtered, Refusal> {
    if req.mode == Mode::Navigate {
        return Err(Refusal::Navigation);
    }
    // Every check is of the request as the chain left it: the current URL, the
    // sticky tainting, and the origin `null` once tainted.
    let origin = req.serialized_origin();
    match req.tainting {
        Tainting::Basic => {
            let mut headers = Headers::new();
            for (n, v) in resp.iter().filter(|(n, _)| !forbidden_response_header(n)) {
                let _ = headers.push(n, v);
            }
            Ok(Filtered::Basic(Exposed {
                status,
                headers,
                body,
            }))
        }
        Tainting::Cors => {
            cors_check(&origin, req.credentials, &resp)?;
            let (all, names) = exposed_names(&resp, req.credentials)?;
            let mut headers = Headers::new();
            for (n, v) in resp.iter() {
                let shown = safelisted_response_header(n) || all || names.iter().any(|x| x == n);
                if shown && !forbidden_response_header(n) {
                    let _ = headers.push(n, v);
                }
            }
            Ok(Filtered::Cors(Exposed {
                status,
                headers,
                body,
            }))
        }
        Tainting::Opaque => {
            resource_policy_check(&origin, req.url(), &resp)?;
            Ok(Filtered::Opaque)
        }
    }
}

/// A navigation's response: the browser's to show, never a page's to read. It
/// is not a [`Filtered`], and there is no `From` or `Into` between them, so a
/// navigation's response cannot reach a page by a conversion: the compiler
/// refuses it (`tests/redirect.rs` holds that as a compile-time check). Keep it
/// so: never add one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Navigated {
    pub status: u16,
    pub headers: Headers,
    pub body: Vec<u8>,
}

/// The response to a [`Request::navigation`], with the chain's CORP unchecked:
/// a top-level navigation is not subject to it.
pub fn finish_navigation(
    req: &Request,
    status: u16,
    resp: Headers,
    body: Vec<u8>,
) -> Result<Navigated, Refusal> {
    if req.mode != Mode::Navigate {
        return Err(Refusal::Navigation);
    }
    Ok(Navigated {
        status,
        headers: resp,
        body,
    })
}

/// The `Cross-Origin-Resource-Policy` check for a `no-cors` request (Fetch 4.1,
/// "cross-origin resource policy check", with the HTML standard's header):
/// `same-origin` allows only the response's own origin; `same-site` allows the
/// same host (the spec says same site, which needs the public-suffix list this
/// crate does not have, so a sibling subdomain is refused here: the stricter
/// side), and not an `https` response to an `http` page; a missing or other
/// value allows. Only the response's first line is read.
pub fn resource_policy_check(origin: &Origin, url: &str, resp: &Headers) -> Result<(), Refusal> {
    let Some(value) = resp.first("cross-origin-resource-policy") else {
        return Ok(());
    };
    let to = origin::parse_url(url).ok_or(Refusal::Url)?;
    if origin::same_origin(origin, &to.origin) {
        return Ok(());
    }
    match trim(value) {
        "same-origin" => Err(Refusal::ResourcePolicy),
        "same-site" => match origin {
            Origin::Tuple { scheme, host, .. }
                if *host == to.host && (scheme == "https" || to.scheme != "https") =>
            {
                Ok(())
            }
            _ => Err(Refusal::ResourcePolicy),
        },
        _ => Ok(()),
    }
}

fn trim(s: &str) -> &str {
    s.trim_matches(|c| c == ' ' || c == '\t')
}
