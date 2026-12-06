//! An HTTP cache for one user, after RFC 9111: what may be stored (section 3),
//! how long it stays fresh (4.2), which stored response answers a request
//! (4.1, `Vary`), how a stale one is revalidated (4.3) and what invalidates it
//! (4.4). It is a private cache (1): `private` responses and `Authorization`
//! requests may be stored, and `s-maxage` and `proxy-revalidate` mean nothing.
//!
//! Only `GET` is cached, and a partial (206) response is not, since this crate
//! reads no ranges. Everything is bounded: entries, bytes, variants of one URL,
//! and the size of one entry, with the least recently used evicted first.

use crate::date;
use crate::headers::{self, Directive, Headers, Once};
use crate::origin::{self, Origin, Partition};
use alloc::string::String;
use alloc::vec::Vec;

pub type Time = u64;

/// How much the cache keeps.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub entries: usize,
    pub bytes: usize,
    /// The most one entry (body, headers and URL) may take.
    pub entry: usize,
    /// Responses kept for one URL under different `Vary` values.
    pub variants: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            entries: 1024,
            bytes: 64 << 20,
            entry: 4 << 20,
            variants: 8,
        }
    }
}

/// RFC 9111 4.2.2: a heuristic freshness lifetime is a tenth of the time since
/// `Last-Modified`, and this crate never takes more than a day of it.
pub const HEURISTIC_CAP: u64 = 86_400;

/// The request a cache is asked about.
#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    /// Whose cache this is: the top-level site and the frame the response was
    /// fetched for (the network partition key, [`Partition`]). A response stored
    /// under one is never served under another.
    pub partition: &'a Partition,
    pub method: &'a str,
    /// An absolute URL; a fragment is not part of the key (RFC 9111 2).
    pub url: &'a str,
    pub headers: &'a Headers,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub headers: Headers,
    pub body: Vec<u8>,
}

/// Why a response was not stored (RFC 9111 3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Not `GET` (3: the method must be one the cache understands).
    Method,
    /// Not a URL this crate reads, or over [`origin::MAX_URL`].
    Url,
    /// A status that is partial, not final, or not cacheable without explicit
    /// freshness (3, RFC 9110 15.1).
    Status,
    /// `no-store` in the request or the response (3, 5.2.1.5, 5.2.2.5).
    NoStore,
    /// `Vary: *` (4.1), or a `Vary` that is not a list of field names.
    Vary,
    /// Over [`Limits::entry`].
    TooBig,
    /// Already stale and nothing to revalidate it with: storing it is no use.
    Useless,
    /// A response with a later `Date` is already stored for the same request (4).
    Older,
    /// A `Cache-Control` of more than 128 members, too many to read whole: not
    /// stored, as a list read short might hide a `no-store`.
    TooMany,
}

/// One stored response, for [`Cache::freshen`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Handle(u64);

/// A stored response and how old it is.
#[derive(Clone, Copy, Debug)]
pub struct Hit<'a> {
    pub response: &'a Response,
    /// Seconds (RFC 9111 4.2.3); the caller sends it as `Age`.
    pub age: u64,
}

#[derive(Debug)]
pub enum Lookup<'a> {
    Miss,
    /// May be used as it is.
    Fresh(Hit<'a>),
    /// Must be revalidated first (4.3): send `conditional` with the request and
    /// give the answer to [`Cache::freshen`] (a 304) or [`Cache::store`].
    Stale {
        hit: Hit<'a>,
        conditional: Vec<(&'static str, String)>,
        handle: Handle,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Freshen {
    /// No such entry any more.
    Gone,
    /// The 304's validator is not the stored one's (4.3.4): it answers another
    /// response, so the stored one is left as it is and the caller fetches again.
    Mismatch,
    /// The 304 carries `no-store`: the entry is removed.
    NoStore,
    /// The merged entry is over [`Limits::entry`], or its headers do not fit:
    /// the entry is removed.
    Size,
    /// The merged `Vary` names other fields than the response was selected by,
    /// or is `*`: the entry is removed (4.3.4).
    Vary,
}

#[derive(Clone, Debug)]
struct Entry {
    id: u64,
    partition: Partition,
    key: String,
    /// `Vary`'s field names (lowercase, sorted) with the request's normalized
    /// value of each, none when the request had no such field (4.1).
    vary: Vec<(String, Option<String>)>,
    response: Response,
    request_time: Time,
    response_time: Time,
    date: Time,
    initial_age: u64,
    lifetime: u64,
    no_cache: bool,
    must_revalidate: bool,
    used: u64,
    size: usize,
}

/// The cache.
#[derive(Debug, Default)]
pub struct Cache {
    limits: Limits,
    entries: Vec<Entry>,
    bytes: usize,
    next_id: u64,
    tick: u64,
}

/// RFC 9110 15.1: the statuses that are cacheable by default.
fn cacheable_by_default(status: u16) -> bool {
    matches!(
        status,
        200 | 203 | 204 | 300 | 301 | 308 | 404 | 405 | 410 | 414 | 501
    )
}

fn trim(s: &str) -> &str {
    s.trim_matches(|c| c == ' ' || c == '\t')
}

/// A request value as `Vary` compares it (RFC 9111 4.1: values may be compared
/// after normalizing white space): one space between words, none around.
fn normalize(value: String) -> String {
    let mut out = String::with_capacity(value.len());
    for word in value.split([' ', '\t']).filter(|w| !w.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// The `Cache-Control` directives, none for a field of too many to read whole.
fn cache_control(h: &Headers) -> Option<Vec<Directive>> {
    match h.combined("cache-control") {
        Some(v) => headers::directives(&v),
        None => Some(Vec::new()),
    }
}

/// Header lines a stored response never keeps (RFC 9110 7.6.1 hop-by-hop, and
/// the names `Connection` lists): they describe one connection, not the response.
fn without_hop_by_hop(h: &Headers) -> Headers {
    let mut named: Vec<String> = Vec::new();
    for v in h.get_all("connection") {
        // A `Connection` too long to read names nothing it cannot: the list
        // that is read is all that is dropped, and the rest was never judged.
        named.extend(
            headers::split_list(v)
                .unwrap_or_default()
                .into_iter()
                .map(str::to_ascii_lowercase),
        );
    }
    let mut out = Headers::new();
    for (n, v) in h.iter() {
        let hop = matches!(
            n,
            "connection"
                | "keep-alive"
                | "proxy-authenticate"
                | "proxy-authorization"
                | "te"
                | "trailer"
                | "transfer-encoding"
                | "upgrade"
                | "proxy-connection"
        ) || (named.iter().any(|x| x == n) && !keeps_whatever_connection_says(n));
        if !hop {
            let _ = out.push(n, v);
        }
    }
    out
}

/// Lines a `Connection` header cannot take away: the ones that say what the
/// response is and how long it is good for (RFC 9111 4.1, 4.2, 4.3; RFC 9110
/// 7.6.1 lets a sender name only its own connection's options). A server that
/// lists `Vary` or `ETag` there would otherwise change which request gets the
/// response, or whether it can be revalidated, by what it says about a hop.
fn keeps_whatever_connection_says(name: &str) -> bool {
    matches!(
        name,
        "cache-control"
            | "expires"
            | "date"
            | "age"
            | "vary"
            | "etag"
            | "last-modified"
            | "content-length"
            | "content-encoding"
            | "content-type"
            | "content-range"
            | "location"
    )
}

/// A valid `entity-tag` (RFC 9110 8.8.3): `"` opaque-tag `"`, with an optional `W/`.
fn entity_tag(s: &str) -> Option<&str> {
    let s = trim(s);
    let tag = s.strip_prefix("W/").unwrap_or(s);
    let inner = tag.strip_prefix('"')?.strip_suffix('"')?;
    inner
        .bytes()
        .all(|b| b == 0x21 || (0x23..=0x7e).contains(&b) || b >= 0x80)
        .then_some(s)
}

/// The weak comparison (RFC 9110 8.8.3.2): equal opaque tags, weakness ignored.
fn weak_eq(a: &str, b: &str) -> bool {
    a.strip_prefix("W/").unwrap_or(a) == b.strip_prefix("W/").unwrap_or(b)
}

struct Analysis {
    lifetime: u64,
    initial_age: u64,
    date: Time,
    no_cache: bool,
    must_revalidate: bool,
    no_store: bool,
    /// Freshness from `max-age` or `Expires`, not from a heuristic.
    explicit: bool,
}

/// RFC 9111 4.2.1 (freshness lifetime) and 4.2.3 (age at the time of storing).
fn analyse(resp: &Response, request_time: Time, response_time: Time) -> Option<Analysis> {
    let cc = cache_control(&resp.headers)?;
    // RFC 9110 6.6.1: no `Date`, or one that is not, is the time received; and
    // one past the time received is no later than it, or a response could claim
    // a future date to be "newer" than every other and never be replaced.
    let date = resp
        .headers
        .first("date")
        .and_then(|d| date::parse(d, response_time))
        .unwrap_or(response_time)
        .min(response_time);
    // 4.2.1: `max-age`, else `Expires` less `Date`, else a heuristic. A `max-age`
    // that does not parse or is given twice differently makes the response stale
    // at once, and so does an `Expires` that is not a date (including `0`).
    let (lifetime, explicit) = match headers::once(&cc, "max-age") {
        Once::One(d) => (
            d.value
                .as_deref()
                .and_then(headers::delta_seconds)
                .unwrap_or(0),
            true,
        ),
        Once::Conflict => (0, true),
        Once::Absent => match resp.headers.first("expires") {
            Some(e) => (
                date::parse(e, response_time).map_or(0, |x| x.saturating_sub(date)),
                true,
            ),
            None => {
                let lm = resp
                    .headers
                    .first("last-modified")
                    .and_then(|l| date::parse(l, response_time))
                    .filter(|&l| l < date);
                (
                    lm.map_or(0, |l| ((date - l) / 10).min(HEURISTIC_CAP)),
                    false,
                )
            }
        },
    };
    // 4.2.3: the larger of the age the date says and the age the response
    // carries plus the time the exchange took. An `Age` that is not a number is 0.
    let apparent = response_time.saturating_sub(date);
    let age = resp
        .headers
        .first("age")
        .and_then(headers::delta_seconds)
        .unwrap_or(0);
    let corrected = age.saturating_add(response_time.saturating_sub(request_time));
    Some(Analysis {
        lifetime,
        initial_age: apparent.max(corrected),
        date,
        no_cache: headers::has(&cc, "no-cache"),
        must_revalidate: headers::has(&cc, "must-revalidate"),
        no_store: headers::has(&cc, "no-store"),
        explicit,
    })
}

fn has_validator(h: &Headers, now: Time) -> bool {
    h.first("etag").is_some_and(|e| entity_tag(e).is_some())
        || h.first("last-modified")
            .is_some_and(|l| date::parse(l, now).is_some())
}

fn strip_fragment(url: &str) -> &str {
    url.split_once('#').map_or(url, |(u, _)| u)
}

impl Cache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_limits(limits: Limits) -> Self {
        Self {
            limits,
            ..Self::default()
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Bytes held.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Stores `resp`, the answer to `req` sent at `request_time` and received in
    /// full at `response_time` (RFC 9111 4.2.3's two times), if section 3 lets it.
    pub fn store(
        &mut self,
        req: &Request,
        resp: Response,
        request_time: Time,
        response_time: Time,
    ) -> Result<Handle, Refused> {
        let key = strip_fragment(req.url);
        let partition = req.partition.clone();
        if req.method != "GET" {
            return Err(Refused::Method);
        }
        if origin::parse_url(key).is_none() {
            return Err(Refused::Url);
        }
        // 3: no `no-store` in the request or the response.
        match cache_control(req.headers) {
            None => return Err(Refused::TooMany),
            Some(rc) if headers::has(&rc, "no-store") => return Err(Refused::NoStore),
            Some(_) => {}
        }
        // A final status; 206 is a part and 304 only says "use the stored one".
        if !(200..=599).contains(&resp.status) || matches!(resp.status, 206 | 304) {
            return Err(Refused::Status);
        }
        // Judged on the lines as they came: `Connection: cache-control` must not
        // hide a `no-store` from this check by being stripped first (RFC 9111
        // 3, RFC 9110 7.6.1 name only the connection's own options).
        let a = analyse(&resp, request_time, response_time).ok_or(Refused::TooMany)?;
        // `Vary` and the validators too are read as received, before anything
        // is dropped from the lines.
        let vary = vary_of(&resp.headers, req.headers)?;
        let validated = has_validator(&resp.headers, response_time);
        let headers = without_hop_by_hop(&resp.headers);
        let resp = Response { headers, ..resp };
        if a.no_store {
            return Err(Refused::NoStore);
        }
        // 3: a status not cacheable by default needs explicit freshness.
        if !cacheable_by_default(resp.status) && !a.explicit {
            return Err(Refused::Status);
        }
        let size = resp.body.len() + resp.headers.bytes() + key.len();
        if size > self.limits.entry || size > self.limits.bytes {
            return Err(Refused::TooBig);
        }
        if (a.lifetime == 0 || a.no_cache) && !validated {
            return Err(Refused::Useless);
        }
        let same = |e: &Entry| e.partition == partition && e.key == key && e.vary == vary;
        if self.entries.iter().any(|e| same(e) && e.date > a.date) {
            return Err(Refused::Older);
        }
        // The variant this one replaces, if any (4.1: one response per selection).
        if let Some(at) = self.entries.iter().position(same) {
            self.remove_at(at);
        }
        let of_key = |e: &Entry| e.partition == partition && e.key == key;
        while self.entries.iter().filter(|e| of_key(e)).count() >= self.limits.variants.max(1) {
            self.evict_where(of_key);
        }
        self.next_id += 1;
        self.tick += 1;
        let entry = Entry {
            id: self.next_id,
            partition,
            key: key.into(),
            vary,
            request_time,
            response_time,
            date: a.date,
            initial_age: a.initial_age,
            lifetime: a.lifetime,
            no_cache: a.no_cache,
            must_revalidate: a.must_revalidate,
            used: self.tick,
            size,
            response: resp,
        };
        self.bytes += size;
        self.entries.push(entry);
        let id = self.next_id;
        while (self.entries.len() > self.limits.entries || self.bytes > self.limits.bytes)
            && self.entries.len() > 1
        {
            self.evict_where(|e| e.id != id);
        }
        Ok(Handle(id))
    }

    fn remove_at(&mut self, at: usize) {
        let e = self.entries.swap_remove(at);
        self.bytes = self.bytes.saturating_sub(e.size);
    }

    /// Removes the least recently used entry `pick` accepts.
    fn evict_where(&mut self, pick: impl Fn(&Entry) -> bool) {
        let at = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| pick(e))
            .min_by_key(|(_, e)| e.used)
            .map(|(i, _)| i);
        match at {
            Some(at) => self.remove_at(at),
            None => {
                // Nothing to pick: drop the oldest of all, so the loop ends.
                if let Some(at) = self
                    .entries
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, e)| e.used)
                    .map(|(i, _)| i)
                {
                    self.remove_at(at);
                }
            }
        }
    }

    /// The stored response for `req` and what may be done with it at `now`
    /// (RFC 9111 4): the one whose `Vary` fields match and whose `Date` is the
    /// latest (4), fresh (4.2), or stale and revalidatable (4.3), or none.
    pub fn lookup<'a>(&'a mut self, req: &Request, now: Time) -> Lookup<'a> {
        if req.method != "GET" {
            return Lookup::Miss;
        }
        let key = strip_fragment(req.url);
        let best = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                e.partition == *req.partition && e.key == key && vary_matches(e, req.headers)
            })
            .max_by_key(|(_, e)| (e.date, e.response_time))
            .map(|(i, _)| i);
        let Some(at) = best else { return Lookup::Miss };
        self.tick += 1;
        self.entries[at].used = self.tick;
        let e = &self.entries[at];
        let age = e
            .initial_age
            .saturating_add(now.saturating_sub(e.response_time));
        // A request `Cache-Control` too long to read is read as `no-cache`.
        let overflow = cache_control(req.headers).is_none();
        let rc = cache_control(req.headers).unwrap_or_default();
        // 5.4: `Pragma: no-cache` means `Cache-Control: no-cache` to a request
        // that has no `Cache-Control`.
        let req_no_cache = overflow
            || headers::has(&rc, "no-cache")
            || (!req.headers.contains("cache-control")
                && req.headers.get_all("pragma").any(|p| {
                    headers::split_list(p)
                        .is_none_or(|ms| ms.iter().any(|m| m.eq_ignore_ascii_case("no-cache")))
                }));
        let num = |name: &str| match headers::once(&rc, name) {
            Once::One(d) => d.value.as_deref().and_then(headers::delta_seconds),
            _ => None,
        };
        // 5.2.1.1 `max-age`: no response older than this. 5.2.1.3 `min-fresh`:
        // none that would go stale within this.
        let young_enough = num("max-age").is_none_or(|m| age <= m);
        let fresh = age < e.lifetime && e.lifetime - age >= num("min-fresh").unwrap_or(0);
        // 5.2.1.2 `max-stale`: a stale one up to this much (any, with no value),
        // never past `must-revalidate` (5.2.2.2) or `no-cache` (5.2.2.4).
        let stale_ok = match rc.iter().find(|d| d.name == "max-stale") {
            Some(d) if d.valid => match d.value.as_deref() {
                None => Some(u64::MAX),
                Some(v) => headers::delta_seconds(v),
            },
            _ => None,
        }
        .is_some_and(|s| age >= e.lifetime && age - e.lifetime <= s);
        let usable = !e.no_cache
            && !req_no_cache
            && young_enough
            && !e.must_revalidate_blocks(stale_ok)
            && (fresh || stale_ok);
        let hit = Hit {
            response: &e.response,
            age,
        };
        if usable {
            return Lookup::Fresh(hit);
        }
        let conditional = conditional_of(&e.response.headers, now);
        if conditional.is_empty() {
            return Lookup::Miss;
        }
        Lookup::Stale {
            hit,
            conditional,
            handle: Handle(e.id),
        }
    }

    /// The stored response answered `304 Not Modified` (RFC 9111 4.3.3-4.3.4),
    /// sent at `request_time` and received at `response_time`.
    ///
    /// The 304 selects the stored response by its validator (4.3.4): a strong
    /// `ETag` selects one with the same strong `ETag`; a weak one, one with the
    /// same opaque tag; with no `ETag`, a `Last-Modified` equal to the stored one;
    /// with no validator, the stored response only if it is the one for its URL
    /// in this partition. Else nothing is updated (`Mismatch`).
    ///
    /// Then the 304's header lines replace the stored ones (not the ones that
    /// describe the body, 3.2) and the freshness starts again. The merged entry
    /// is judged as a stored one is: a `no-store` (read on the lines as received)
    /// or a `Vary` other than the one it was selected by removes it, one over
    /// [`Limits::entry`] removes it, and the cache is brought back under its
    /// bytes.
    pub fn freshen(
        &mut self,
        handle: Handle,
        not_modified: &Headers,
        request_time: Time,
        response_time: Time,
    ) -> Result<(), Freshen> {
        let at = self
            .entries
            .iter()
            .position(|e| e.id == handle.0)
            .ok_or(Freshen::Gone)?;
        let stored = &self.entries[at];
        let old = |name: &str| stored.response.headers.first(name).map(trim);
        let selected = match not_modified.first("etag").map(trim) {
            Some(new) if !new.starts_with("W/") => old("etag") == Some(new),
            Some(new) => old("etag").is_some_and(|o| weak_eq(new, o)),
            None => match not_modified.first("last-modified").map(trim) {
                Some(lm) => old("last-modified") == Some(lm),
                // RFC 9111 4.3.4: no validator in the 304 selects only a stored
                // response that has none either, and is the only one for the URL.
                None => {
                    old("etag").is_none()
                        && old("last-modified").is_none()
                        && self
                            .entries
                            .iter()
                            .filter(|e| e.partition == stored.partition && e.key == stored.key)
                            .count()
                            == 1
                }
            },
        };
        if !selected {
            return Err(Freshen::Mismatch);
        }
        // `no-store` on the lines as received: stripping `Connection`'s names
        // first would let one hide it.
        match cache_control(not_modified) {
            Some(rc) if !headers::has(&rc, "no-store") => {}
            Some(_) => {
                self.remove_at(at);
                return Err(Freshen::NoStore);
            }
            None => {
                self.remove_at(at);
                return Err(Freshen::Size);
            }
        }
        let fresh = without_hop_by_hop(not_modified);
        let mut merged = Headers::new();
        let keep_body =
            |n: &str| matches!(n, "content-length" | "content-encoding" | "content-range");
        let built = (|| {
            for (n, v) in stored.response.headers.iter() {
                if keep_body(n) || !fresh.contains(n) {
                    merged.push(n, v).ok()?;
                }
            }
            for (n, v) in fresh.iter().filter(|(n, _)| !keep_body(n)) {
                merged.push(n, v).ok()?;
            }
            Some(())
        })();
        let response = Response {
            status: stored.response.status,
            headers: merged,
            body: stored.response.body.clone(),
        };
        let size = response.body.len() + response.headers.bytes() + stored.key.len();
        let analysis = analyse(&response, request_time, response_time);
        let same_vary = |merged: &Headers| {
            let names = vary_names(merged)?;
            let kept: Vec<&str> = stored.vary.iter().map(|(n, _)| n.as_str()).collect();
            (names.iter().map(String::as_str).eq(kept.iter().copied())).then_some(())
        };
        let (Some(()), Some(a), Some(())) = (built, analysis, same_vary(&response.headers)) else {
            let err = if built.is_none() || size > self.limits.entry {
                Freshen::Size
            } else {
                Freshen::Vary
            };
            self.remove_at(at);
            return Err(err);
        };
        if size > self.limits.entry || size > self.limits.bytes {
            self.remove_at(at);
            return Err(Freshen::Size);
        }
        let e = &mut self.entries[at];
        self.bytes = (self.bytes + size).saturating_sub(e.size);
        e.size = size;
        e.response = response;
        e.request_time = request_time;
        e.response_time = response_time;
        e.date = a.date;
        e.initial_age = a.initial_age;
        e.lifetime = a.lifetime;
        e.no_cache = a.no_cache;
        e.must_revalidate = a.must_revalidate;
        let id = e.id;
        while self.bytes > self.limits.bytes && self.entries.len() > 1 {
            self.evict_where(|e| e.id != id);
        }
        Ok(())
    }

    /// RFC 9111 4.4: an unsafe request (not `GET`, `HEAD`, `OPTIONS` or `TRACE`)
    /// that got a 2xx or 3xx answer invalidates the stored responses for its
    /// target and for the URLs its `Location` and `Content-Location` name, the
    /// last two only when they are of the target's own origin (4.4: another
    /// host's is not this response's to invalidate).
    pub fn invalidate(&mut self, method: &str, url: &str, status: u16, resp: &Headers) {
        if matches!(method, "GET" | "HEAD" | "OPTIONS" | "TRACE") || !(200..400).contains(&status) {
            return;
        }
        let target = strip_fragment(url);
        let home = Origin::of(target);
        let mut doomed: Vec<String> = alloc::vec![target.into()];
        for name in ["location", "content-location"] {
            if let Some(v) = resp.first(name) {
                let Ok(abs) = crate::cors::resolve_location(target, v) else {
                    continue;
                };
                let abs = strip_fragment(&abs);
                if origin::same_origin(&Origin::of(abs), &home) {
                    doomed.push(abs.into());
                }
            }
        }
        let mut i = 0;
        while i < self.entries.len() {
            if doomed.iter().any(|d| *d == self.entries[i].key) {
                self.remove_at(i);
            } else {
                i += 1;
            }
        }
    }
}

impl Entry {
    /// `must-revalidate` (RFC 9111 5.2.2.2) forbids using a response once stale,
    /// whatever `max-stale` says.
    fn must_revalidate_blocks(&self, stale_ok: bool) -> bool {
        self.must_revalidate && stale_ok
    }
}

/// The field names of a response's `Vary`, lowercase, sorted, once each; none
/// for `*`, a member that is not a field name, or a list too long to read whole
/// (RFC 9111 4.1: `*` never matches, and a `Vary` that cannot be read must not
/// be read as a shorter one).
fn vary_names(resp: &Headers) -> Option<Vec<String>> {
    let Some(v) = resp.combined("vary") else {
        return Some(Vec::new());
    };
    let mut names: Vec<String> = Vec::new();
    for m in headers::split_list(&v)? {
        if m == "*" || !headers::is_token(m) {
            return None;
        }
        names.push(m.to_ascii_lowercase());
    }
    names.sort();
    names.dedup();
    Some(names)
}

/// `Vary` (RFC 9111 4.1): the fields it names and the request's value of each.
fn vary_of(resp: &Headers, req: &Headers) -> Result<Vec<(String, Option<String>)>, Refused> {
    let names = vary_names(resp).ok_or(Refused::Vary)?;
    Ok(names
        .into_iter()
        .map(|n| {
            let value = req.combined(&n).map(normalize);
            (n, value)
        })
        .collect())
}

fn vary_matches(e: &Entry, req: &Headers) -> bool {
    e.vary
        .iter()
        .all(|(n, v)| req.combined(n).map(normalize) == *v)
}

/// The validators to send (RFC 9111 4.3.1; RFC 9110 13.1.1 and 13.1.3): the
/// stored `ETag` and `Last-Modified`, each only if it is well formed.
fn conditional_of(stored: &Headers, now: Time) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    if let Some(tag) = stored.first("etag").and_then(entity_tag) {
        out.push(("if-none-match", tag.into()));
    }
    if let Some(lm) = stored
        .first("last-modified")
        .filter(|l| date::parse(l, now).is_some())
    {
        out.push(("if-modified-since", lm.into()));
    }
    out
}
