//! The Fetch standard's cross-origin rules (fetch.spec.whatwg.org), as logic
//! with no network: the request's mode and credentials, response tainting
//! (4.1 "main fetch"), the CORS check (4.9), the redirect rules (4.4), the
//! cross-origin resource policy check (3.? "Cross-Origin-Resource-Policy
//! check", HTML's header), and the filtered responses a page may read (3.1.4
//! "filtered response").
//!
//! The whole of it comes down to one function, [`finish`]: it takes a response
//! that came back, and returns what the requesting page may see of it, or a
//! refusal. An opaque response is the unit variant [`Filtered::Opaque`]: it has
//! no field that could hold a header or a body, status 0, and nothing here can
//! make one hold them. A CORS response is made only after the CORS check.
//!
//! [`preflight`] has the part for requests that must ask first.

pub mod preflight;

use crate::headers::{self, Headers};
use crate::origin::{self, Origin};
use alloc::string::String;
use alloc::vec::Vec;

/// A request's mode (Fetch 2.2.5, "mode"). `websocket` is not modelled.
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
    /// A URL this crate cannot read, or a scheme other than http and https.
    Url,
    /// Mode `same-origin` and a URL of another origin (4.1, main fetch).
    SameOriginOnly,
    /// Mode `no-cors` with a method that is not `GET`, `HEAD` or `POST`
    /// (Request constructor, "no-cors" needs a CORS-safelisted method).
    NoCorsMethod,
    /// The CORS check failed (4.9).
    CorsCheck,
    /// The preflight failed (4.8).
    Preflight,
    /// A redirect to a URL with a user name or password from a cross-origin
    /// request (4.4, HTTP-redirect fetch).
    RedirectCredentials,
    /// Blocked by `Cross-Origin-Resource-Policy` (3.? CORP check).
    ResourcePolicy,
}

/// What a request is, as the page made it (Fetch 2.2.5): the page's own
/// origin, its URL, mode, credentials mode and the header lines the page set.
#[derive(Clone, Debug)]
pub struct Request {
    method: String,
    url: String,
    origin: Origin,
    mode: Mode,
    credentials: Credentials,
    headers: Headers,
}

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
    ) && headers::split_list(value)
        .iter()
        .any(|m| forbidden_method(m))
}

impl Request {
    /// A request from the page at `origin`. The method, the URL, the mode and
    /// each header line are checked as the Request constructor does (Fetch 5.4).
    pub fn new(
        origin: Origin,
        method: &str,
        url: &str,
        mode: Mode,
        credentials: Credentials,
        header_lines: &[(&str, &str)],
    ) -> Result<Self, Refusal> {
        if !headers::is_token(method) || forbidden_method(method) {
            return Err(Refusal::Method);
        }
        let method = normalize_method(method);
        let parsed = origin::parse_url(url).ok_or(Refusal::Url)?;
        if !matches!(parsed.scheme.as_str(), "http" | "https") {
            return Err(Refusal::Url);
        }
        if mode == Mode::NoCors && !preflight::is_safelisted_method(&method) {
            return Err(Refusal::NoCorsMethod);
        }
        let mut headers = Headers::new();
        for (n, v) in header_lines {
            if is_forbidden_request_header(n, v) {
                return Err(Refusal::ForbiddenHeader);
            }
            headers.push(n, v).map_err(|_| Refusal::Header)?;
        }
        Ok(Self {
            method,
            url: url.into(),
            origin,
            mode,
            credentials,
            headers,
        })
    }

    pub fn method(&self) -> &str {
        &self.method
    }

    pub fn url(&self) -> &str {
        &self.url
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

    /// Whether the URL is of the request's own origin.
    pub fn is_same_origin(&self) -> bool {
        origin::same_origin(&self.origin, &Origin::of(&self.url))
    }

    /// Fetch 4.1, main fetch: what the response will be tainted as. A
    /// same-origin URL is `basic`; for another origin `same-origin` mode is a
    /// network error, `no-cors` taints `opaque` and `cors` taints `cors`. A
    /// navigation is `basic` (its response is the browser's to show, not the
    /// page's to read).
    pub fn tainting(&self) -> Result<Tainting, Refusal> {
        if self.is_same_origin() || self.mode == Mode::Navigate {
            return Ok(Tainting::Basic);
        }
        match self.mode {
            Mode::SameOrigin => Err(Refusal::SameOriginOnly),
            Mode::NoCors => Ok(Tainting::Opaque),
            Mode::Cors | Mode::Navigate => Ok(Tainting::Cors),
        }
    }

    /// Fetch 3.2 "append a request `Origin` header": sent for a `cors` request
    /// and for any method but `GET` and `HEAD`; the origin is `null` when it is
    /// opaque or `tainted` (4.4: a redirect through another origin).
    pub fn origin_header(&self, tainted: bool) -> Option<String> {
        let cors = self.tainting() == Ok(Tainting::Cors);
        if !cors && matches!(self.method.as_str(), "GET" | "HEAD") {
            return None;
        }
        Some(if tainted {
            "null".into()
        } else {
            self.origin.serialize()
        })
    }
}

/// Fetch 3.2.5 "extract header values", for a field that is one value: the
/// single member of the list, none when the field is absent, and a failure
/// (`Err`) when there is more than one line or member, since a check must not
/// guess which a server meant.
fn single(h: &Headers, name: &str) -> Result<Option<String>, Refusal> {
    let mut lines = h.get_all(name);
    let Some(first) = lines.next() else {
        return Ok(None);
    };
    if lines.next().is_some() {
        return Err(Refusal::CorsCheck);
    }
    let members = headers::split_list(first);
    match members.as_slice() {
        [one] => Ok(Some((*one).into())),
        _ => Err(Refusal::CorsCheck),
    }
}

/// Fetch 4.9 "CORS check": the response's `Access-Control-Allow-Origin` must
/// name the request's origin, or be `*` when credentials are not included, and
/// with credentials included `Access-Control-Allow-Credentials` must be `true`
/// (exactly, and case sensitively). A missing, repeated or list-valued
/// `Access-Control-Allow-Origin` fails. An opaque request origin serializes as
/// `null`, which a server may allow by name.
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
        Some(v) if v == "true" => Ok(()),
        _ => Err(Refusal::CorsCheck),
    }
}

/// Fetch 4.4, HTTP-redirect fetch, the steps that bear on origins: a redirect
/// of a `cors` request to a URL that carries a user name or password, from
/// another origin, is an error; and a redirect from one origin to another,
/// after the request already left its own, makes the request's origin
/// `tainted`, so it is sent as `null` from then on. `tainted` is the flag so far.
/// A relative `location` is of the current URL's origin.
pub fn follow_redirect(
    req: &Request,
    current_url: &str,
    location: &str,
    tainted: bool,
) -> Result<bool, Refusal> {
    let current = Origin::of(current_url);
    let abs;
    let target = if let Some(rest) = location.strip_prefix("//") {
        let scheme = origin::parse_url(current_url).map_or(String::new(), |u| u.scheme);
        abs = alloc::format!("{scheme}://{rest}");
        &abs
    } else if location.contains("://") {
        location
    } else {
        // A relative reference stays on the current URL's origin.
        return Ok(tainted);
    };
    let to = origin::parse_url(target).ok_or(Refusal::Url)?;
    if !matches!(to.scheme.as_str(), "http" | "https") {
        return Err(Refusal::Url);
    }
    if to.has_credentials
        && (req.mode == Mode::Cors || req.tainting() == Ok(Tainting::Cors))
        && !origin::same_origin(&req.origin, &to.origin)
    {
        return Err(Refusal::RedirectCredentials);
    }
    let left = !origin::same_origin(&req.origin, &current);
    Ok(tainted || (left && !origin::same_origin(&current, &to.origin)))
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
fn exposed_names(resp: &Headers, credentials: Credentials) -> (bool, Vec<String>) {
    let mut names = Vec::new();
    let mut all = false;
    for line in resp.get_all("access-control-expose-headers") {
        for m in headers::split_list(line) {
            if m == "*" && credentials != Credentials::Include {
                all = true;
            } else if headers::is_token(m) {
                names.push(m.to_ascii_lowercase());
            }
        }
    }
    (all, names)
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
    match req.tainting()? {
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
            cors_check(&req.origin, req.credentials, &resp)?;
            let (all, names) = exposed_names(&resp, req.credentials);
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
            resource_policy_check(&req.origin, &req.url, &resp)?;
            Ok(Filtered::Opaque)
        }
    }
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
