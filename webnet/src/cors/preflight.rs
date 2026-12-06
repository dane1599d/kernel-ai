//! The CORS preflight (Fetch 4.8): which requests must ask first (the CORS-safelist,
//! 2.2.1 and 2.2.2), the `OPTIONS` request that asks, the check of its answer,
//! and the cache of answers (4.8 "CORS-preflight cache").

use super::{Credentials, Refusal, Request, Tainting, cors_check};
use crate::headers::{self, Headers};
use crate::origin::{Origin, Partition};
use alloc::string::String;
use alloc::vec::Vec;

/// Fetch 2.2.1 "CORS-safelisted method": `GET`, `HEAD`, `POST`.
pub fn is_safelisted_method(m: &str) -> bool {
    matches!(m, "GET" | "HEAD" | "POST")
}

/// Fetch 2.2.2 "CORS-unsafe request-header byte": a control byte but tab, one of
/// `"():<>?@[\]{}`, or DEL.
fn unsafe_byte(b: u8) -> bool {
    (b < 0x20 && b != b'\t') || b == 0x7f || b"\"():<>?@[\\]{}".contains(&b)
}

/// `Range` as 2.2.2's "simple range header value": `bytes=` start `-` and an
/// optional end, digits only, the end not before the start.
fn simple_range(v: &str) -> bool {
    let Some(r) = v.strip_prefix("bytes=") else {
        return false;
    };
    let Some((start, end)) = r.split_once('-') else {
        return false;
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(start) {
        return false;
    }
    if end.is_empty() {
        return true;
    }
    match (start.parse::<u64>(), end.parse::<u64>()) {
        (Ok(a), Ok(b)) => digits(end) && a <= b,
        // Too many digits to be a number: not a simple range.
        _ => false,
    }
}

/// Fetch 2.2.2 "CORS-safelisted request-header": `Accept`, `Accept-Language`,
/// `Content-Language`, a simple `Range`, and `Content-Type` of a form's three
/// types, each with a short value (128 bytes) free of unsafe bytes.
pub fn is_safelisted_header(name: &str, value: &str) -> bool {
    if value.len() > 128 {
        return false;
    }
    match name.to_ascii_lowercase().as_str() {
        "accept" => !value.bytes().any(unsafe_byte),
        "accept-language" | "content-language" => value.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b' ' | b'*' | b',' | b'-' | b'.' | b';' | b'=')
        }),
        "content-type" => {
            if value.bytes().any(unsafe_byte) {
                return false;
            }
            let essence = value
                .split(';')
                .next()
                .unwrap_or("")
                .trim_matches(|c| c == ' ' || c == '\t');
            [
                "application/x-www-form-urlencoded",
                "multipart/form-data",
                "text/plain",
            ]
            .iter()
            .any(|t| essence.eq_ignore_ascii_case(t))
        }
        "range" => simple_range(value),
        _ => false,
    }
}

/// Fetch 2.2.2 "CORS-unsafe request-header names": the lowercase names of the
/// headers that are not safelisted, sorted, without repeats. When the values of
/// the safelisted headers together pass 1024 bytes they all count as unsafe too.
pub fn unsafe_header_names(h: &Headers) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut safelisted_bytes = 0usize;
    for (n, v) in h.iter() {
        if is_safelisted_header(n, v) {
            safelisted_bytes += v.len();
        } else {
            names.push(n.into());
        }
    }
    if safelisted_bytes > 1024 {
        names.extend(
            h.iter()
                .filter(|(n, v)| is_safelisted_header(n, v))
                .map(|(n, _)| String::from(n)),
        );
    }
    names.sort();
    names.dedup();
    names
}

/// The preflight request (Fetch 4.8, step 1 of "CORS-preflight fetch"): `OPTIONS`
/// to the same URL, with `Origin`, `Access-Control-Request-Method` and, when the
/// request has unsafe headers, `Access-Control-Request-Headers` listing them.
/// No credentials and no body. `Accept: */*` is added, as Fetch 4.8 does. The
/// origin is `null` once the request's origin is tainted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreflightRequest {
    pub url: String,
    pub headers: Headers,
}

/// Whether `req` must be preflighted: a `cors`-tainted request (another origin)
/// whose method is not safelisted or that has an unsafe header (4.1, step "if
/// ... CORS-unsafe request-header names is not empty or the method is not
/// safelisted"). A same-origin or `no-cors` request never is.
pub fn needs_preflight(req: &Request) -> bool {
    req.tainting() == Tainting::Cors
        && req.mode() == super::Mode::Cors
        && (!is_safelisted_method(req.method()) || !unsafe_header_names(req.headers()).is_empty())
}

pub fn preflight_request(req: &Request) -> PreflightRequest {
    let mut headers = Headers::new();
    let origin = if req.tainted_origin() {
        String::from("null")
    } else {
        req.origin().serialize()
    };
    let _ = headers.push("origin", &origin);
    let _ = headers.push("accept", "*/*");
    let _ = headers.push("access-control-request-method", req.method());
    let names = unsafe_header_names(req.headers());
    if !names.is_empty() {
        let _ = headers.push("access-control-request-headers", &names.join(","));
    }
    PreflightRequest {
        url: req.url().into(),
        headers,
    }
}

/// What a passed preflight allows, for the cache.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Permit {
    /// Seconds, as the server said and held to [`MAX_AGE_CAP`], or 5 (4.8).
    pub max_age: u64,
    pub methods: Vec<String>,
    pub headers: Vec<String>,
    /// `*` was honoured (credentials not included).
    pub any_method: bool,
    pub any_header: bool,
}

/// The longest an answer is kept: two hours, the cap Chrome applies (Fetch 4.8:
/// "optionally a user agent may cap"), and the default is 5 seconds.
pub const MAX_AGE_CAP: u64 = 7200;
pub const DEFAULT_MAX_AGE: u64 = 5;

fn list(h: &Headers, name: &str) -> Result<Vec<String>, Refusal> {
    let mut out = Vec::new();
    for line in h.get_all(name) {
        // A list too long to read whole fails the answer, never passes it short.
        for m in headers::split_list(line).ok_or(Refusal::Preflight)? {
            if !headers::is_token(m) && m != "*" {
                return Err(Refusal::Preflight);
            }
            out.push(m.into());
        }
    }
    Ok(out)
}

/// Fetch 4.8 "CORS-preflight fetch", step on the response: the CORS check must
/// pass (with the preflight's own credentials mode, and the origin `null` once
/// the request is tainted, as the preflight was sent with it), the status be 2xx, the
/// method allowed (a safelisted one needs no listing), and every unsafe header
/// listed by name (`*` covers them when credentials are not included, but never
/// `Authorization`, which must be named).
pub fn check_preflight(req: &Request, status: u16, resp: &Headers) -> Result<Permit, Refusal> {
    cors_check(&req.serialized_origin(), req.credentials(), resp)
        .map_err(|_| Refusal::Preflight)?;
    if !(200..=299).contains(&status) {
        return Err(Refusal::Preflight);
    }
    let methods = list(resp, "access-control-allow-methods")?;
    let names: Vec<String> = list(resp, "access-control-allow-headers")?
        .into_iter()
        .map(|n| n.to_ascii_lowercase())
        .collect();
    let wild = req.credentials() != Credentials::Include;
    let any_method = wild && methods.iter().any(|m| m == "*");
    let any_header = wild && names.iter().any(|n| n == "*");
    if !any_method
        && !methods.iter().any(|m| m == req.method())
        && !is_safelisted_method(req.method())
    {
        return Err(Refusal::Preflight);
    }
    // `Authorization` is covered by no wildcard (2.2.2, "CORS non-wildcard
    // request-header name").
    if req.headers().contains("authorization") && !names.iter().any(|n| n == "authorization") {
        return Err(Refusal::Preflight);
    }
    for n in unsafe_header_names(req.headers()) {
        if !any_header && !names.contains(&n) {
            return Err(Refusal::Preflight);
        }
    }
    let max_age = match resp
        .first("access-control-max-age")
        .and_then(|v| headers::delta_seconds(v.trim_matches(|c| c == ' ' || c == '\t')))
    {
        Some(n) => n.min(MAX_AGE_CAP),
        None => DEFAULT_MAX_AGE,
    };
    Ok(Permit {
        max_age,
        methods,
        headers: names,
        any_method,
        any_header,
    })
}

#[derive(Clone, Debug)]
struct Cached {
    partition: Partition,
    origin: String,
    url: String,
    include: bool,
    permit: Permit,
    expires: u64,
}

/// Fetch 4.8 "CORS-preflight cache": answers kept by network partition key,
/// request origin, URL and whether credentials were included, so a repeat of the same unsafe request
/// does not ask again until the answer's `Access-Control-Max-Age` ends. At most
/// [`MAX_ANSWERS`] are kept, the one ending first going first.
#[derive(Debug, Default)]
pub struct PreflightCache {
    answers: Vec<Cached>,
}

pub const MAX_ANSWERS: usize = 256;

impl PreflightCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.answers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.answers.is_empty()
    }

    fn key(origin: &Origin, req: &Request) -> (String, String, bool) {
        (
            origin.serialize(),
            req.url().into(),
            req.credentials() == Credentials::Include,
        )
    }

    /// Keeps a passed preflight's answer for `req` in `partition`, at `now`. An
    /// opaque or tainted origin is not kept (its `null` is every such origin's
    /// name). A `max-age` of 0 keeps nothing.
    pub fn insert(&mut self, partition: &Partition, req: &Request, permit: Permit, now: u64) {
        if permit.max_age == 0 || matches!(req.origin(), Origin::Opaque) || req.tainted_origin() {
            return;
        }
        let (origin, url, include) = Self::key(req.origin(), req);
        self.answers.retain(|c| {
            c.expires > now
                && !(c.partition == *partition
                    && c.origin == origin
                    && c.url == url
                    && c.include == include)
        });
        let soonest = self
            .answers
            .iter()
            .enumerate()
            .min_by_key(|(_, c)| c.expires);
        if self.answers.len() >= MAX_ANSWERS
            && let Some(i) = soonest.map(|(i, _)| i)
        {
            self.answers.swap_remove(i);
        }
        let expires = now.saturating_add(permit.max_age);
        self.answers.push(Cached {
            partition: partition.clone(),
            origin,
            url,
            include,
            permit,
            expires,
        });
    }

    /// Whether a kept answer allows `req` now without asking: the method listed
    /// (or safelisted, or `*`) and every unsafe header listed (or `*`), and
    /// `Authorization` named.
    pub fn allows(&self, partition: &Partition, req: &Request, now: u64) -> bool {
        if req.tainted_origin() {
            return false;
        }
        let (origin, url, include) = Self::key(req.origin(), req);
        let Some(c) = self.answers.iter().find(|c| {
            c.expires > now
                && c.partition == *partition
                && c.origin == origin
                && c.url == url
                && c.include == include
        }) else {
            return false;
        };
        let p = &c.permit;
        let method = p.any_method
            || is_safelisted_method(req.method())
            || p.methods.iter().any(|m| m == req.method());
        let auth = !req.headers().contains("authorization")
            || p.headers.iter().any(|n| n == "authorization");
        method
            && auth
            && unsafe_header_names(req.headers())
                .iter()
                .all(|n| p.any_header || p.headers.contains(n))
    }
}
