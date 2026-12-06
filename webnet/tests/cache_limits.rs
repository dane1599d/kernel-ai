//! RFC 9111: what the cache keeps, invalidation, and how much of it.
mod common;
use common::{T0, h};
use webnet::Headers;
use webnet::cache::{Cache, Limits, Lookup, Refused, Request, Response};

const URL: &str = "https://example.test/a";

fn get<'a>(url: &'a str, headers: &'a Headers) -> Request<'a> {
    Request {
        partition: &common::PART,
        method: "GET",
        url,
        headers,
    }
}

fn ok(headers: &[(&str, &str)], body: &str) -> Response {
    Response {
        status: 200,
        headers: h(headers),
        body: body.as_bytes().to_vec(),
    }
}

fn state(cache: &mut Cache, req: &Headers, now: u64) -> &'static str {
    match cache.lookup(&get(URL, req), now) {
        Lookup::Miss => "miss",
        Lookup::Fresh(_) => "fresh",
        Lookup::Stale { .. } => "stale",
    }
}

/// The cache is bounded: entries, bytes, one entry, and variants of one URL;
/// the least recently used goes first.
#[test]
fn the_cache_is_bounded_and_forgets_the_least_recently_used() {
    let none = Headers::new();
    let fresh = [("cache-control", "max-age=600")];
    let limits = Limits {
        entries: 3,
        bytes: 10_000,
        entry: 2_000,
        variants: 2,
    };
    let mut c = Cache::with_limits(limits);
    let u = |n: u32| format!("https://example.test/{n}");
    for n in 0..3 {
        c.store(&get(&u(n), &none), ok(&fresh, "x"), T0, T0)
            .unwrap();
    }
    // Use 0, so 1 is the oldest.
    assert!(matches!(c.lookup(&get(&u(0), &none), T0), Lookup::Fresh(_)));
    c.store(&get(&u(3), &none), ok(&fresh, "x"), T0, T0)
        .unwrap();
    assert_eq!(c.len(), 3);
    assert_eq!(state_of(&mut c, &u(1)), "miss");
    assert_eq!(state_of(&mut c, &u(0)), "fresh");
    // One entry too big is refused, and none is dropped for it.
    let big = Response {
        status: 200,
        headers: h(&fresh),
        body: vec![0; 2_001],
    };
    assert_eq!(
        c.store(&get(&u(9), &none), big, T0, T0),
        Err(Refused::TooBig)
    );
    assert_eq!(c.len(), 3);
    // Bytes: the total stays under its bound.
    let mut c = Cache::with_limits(limits);
    for n in 0..20 {
        let r = Response {
            status: 200,
            headers: h(&fresh),
            body: vec![0; 1_500],
        };
        c.store(&get(&u(n), &none), r, T0, T0).unwrap();
        assert!(c.bytes() <= 10_000);
    }
    // Variants: a third selection of one URL drops the oldest of that URL.
    let mut c = Cache::with_limits(limits);
    let vary = [
        ("vary", "accept-language"),
        ("cache-control", "max-age=600"),
    ];
    for lang in ["a", "b", "c"] {
        let rq = h(&[("accept-language", lang)]);
        c.store(&get(URL, &rq), ok(&vary, lang), T0, T0).unwrap();
    }
    assert_eq!(c.len(), 2);
    assert_eq!(state(&mut c, &h(&[("accept-language", "a")]), T0), "miss");
    assert_eq!(state(&mut c, &h(&[("accept-language", "c")]), T0), "fresh");
}

fn state_of(c: &mut Cache, url: &str) -> &'static str {
    let none = Headers::new();
    match c.lookup(
        &Request {
            partition: &common::PART,
            method: "GET",
            url,
            headers: &none,
        },
        T0,
    ) {
        Lookup::Miss => "miss",
        Lookup::Fresh(_) => "fresh",
        Lookup::Stale { .. } => "stale",
    }
}

/// A private cache (RFC 9111 1): `private` and an `Authorization` request may be
/// stored, and `s-maxage` is no lifetime.
#[test]
fn it_is_a_private_cache() {
    let auth = h(&[("authorization", "Bearer x")]);
    let none = Headers::new();
    let mut c = Cache::new();
    c.store(
        &get(URL, &auth),
        ok(&[("cache-control", "private, max-age=60")], "x"),
        T0,
        T0,
    )
    .unwrap();
    assert_eq!(state(&mut c, &none, T0), "fresh");
    let mut c = Cache::new();
    let hs = [("cache-control", "s-maxage=600")];
    assert_eq!(
        c.store(&get(URL, &none), ok(&hs, "x"), T0, T0),
        Err(Refused::Useless)
    );
}

/// Hop-by-hop lines are not kept (RFC 9110 7.6.1), nor those `Connection` names.
#[test]
fn hop_by_hop_lines_are_not_stored() {
    let none = Headers::new();
    let mut c = Cache::new();
    let r = ok(
        &[
            ("cache-control", "max-age=60"),
            ("connection", "x-private, keep-alive"),
            ("x-private", "1"),
            ("keep-alive", "timeout=5"),
            ("transfer-encoding", "chunked"),
            ("x-public", "1"),
        ],
        "b",
    );
    c.store(&get(URL, &none), r, T0, T0).unwrap();
    let Lookup::Fresh(hit) = c.lookup(&get(URL, &none), T0) else {
        panic!()
    };
    let names: Vec<_> = hit.response.headers.iter().map(|(n, _)| n).collect();
    assert_eq!(names, ["cache-control", "x-public"]);
}
