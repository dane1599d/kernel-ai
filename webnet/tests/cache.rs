//! RFC 9111, section by section.
mod common;
use common::{T0, date, h};
use webnet::Headers;
use webnet::cache::{Cache, Freshen, Lookup, Refused, Request, Response};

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

fn stored(cache: &mut Cache, headers: &[(&str, &str)], at: u64) {
    let none = Headers::new();
    cache
        .store(&get(URL, &none), ok(headers, "body"), at, at)
        .unwrap();
}

fn state(cache: &mut Cache, req: &Headers, now: u64) -> &'static str {
    match cache.lookup(&get(URL, req), now) {
        Lookup::Miss => "miss",
        Lookup::Fresh(_) => "fresh",
        Lookup::Stale { .. } => "stale",
    }
}

/// 4.2.1: `max-age` makes a response fresh for that long, and no longer.
#[test]
fn max_age_is_the_freshness_lifetime() {
    let none = Headers::new();
    let mut c = Cache::new();
    stored(
        &mut c,
        &[("cache-control", "max-age=60"), ("etag", "\"v1\"")],
        T0,
    );
    assert_eq!(state(&mut c, &none, T0), "fresh");
    assert_eq!(state(&mut c, &none, T0 + 59), "fresh");
    // Fresh means a lifetime greater than the age: at 60 it is stale.
    assert_eq!(state(&mut c, &none, T0 + 60), "stale");
}

/// 4.2.1: `max-age` wins over `Expires`; `Expires` less `Date` otherwise.
#[test]
fn expires_counts_only_without_max_age() {
    let none = Headers::new();
    let mut c = Cache::new();
    stored(
        &mut c,
        &[
            ("date", &date(T0)),
            ("expires", &date(T0 + 100)),
            ("etag", "\"a\""),
        ],
        T0,
    );
    assert_eq!(state(&mut c, &none, T0 + 99), "fresh");
    assert_eq!(state(&mut c, &none, T0 + 100), "stale");
    let mut c = Cache::new();
    stored(
        &mut c,
        &[
            ("date", &date(T0)),
            ("expires", &date(T0 + 100)),
            ("cache-control", "max-age=10"),
            ("etag", "\"a\""),
        ],
        T0,
    );
    assert_eq!(state(&mut c, &none, T0 + 10), "stale");
}

/// 4.2.1: an `Expires` that is not a date, `0` for one, is already past.
#[test]
fn an_expires_that_is_not_a_date_is_expired() {
    let none = Headers::new();
    for bad in ["0", "-1", "soon", ""] {
        let mut c = Cache::new();
        stored(&mut c, &[("expires", bad), ("etag", "\"a\"")], T0);
        assert_eq!(state(&mut c, &none, T0), "stale", "{bad:?}");
    }
}

/// 4.2.1: a `max-age` that is not a number, or two that disagree, is stale.
#[test]
fn a_malformed_or_conflicting_max_age_makes_it_stale() {
    let none = Headers::new();
    for cc in [
        "max-age=abc",
        "max-age=-5",
        "max-age=1.5",
        "max-age=",
        "max-age",
        "max-age=60, max-age=120",
        "max-age=\"60",
    ] {
        let mut c = Cache::new();
        stored(&mut c, &[("cache-control", cc), ("etag", "\"a\"")], T0);
        assert_eq!(state(&mut c, &none, T0), "stale", "{cc:?}");
    }
    // The same value twice is no conflict; a quoted number is a number (5.2).
    for cc in ["max-age=60, max-age=60", "max-age=\"60\""] {
        let mut c = Cache::new();
        stored(&mut c, &[("cache-control", cc)], T0);
        assert_eq!(state(&mut c, &none, T0 + 1), "fresh", "{cc:?}");
    }
}

/// RFC 9111 1.2.2: a number too large for the arithmetic is 2^31 seconds, and
/// no arithmetic on it overflows.
#[test]
fn a_huge_max_age_is_two_to_the_31_seconds_and_nothing_overflows() {
    let none = Headers::new();
    let mut c = Cache::new();
    let huge = "9".repeat(5000);
    stored(
        &mut c,
        &[
            ("cache-control", &format!("max-age={huge}")),
            ("age", &huge),
        ],
        T0,
    );
    // The age header is huge too: the stored age is 2^31, the lifetime is 2^31,
    // so it is stale at once, and with no validator a miss.
    assert_eq!(state(&mut c, &none, T0), "miss");
    let mut c = Cache::new();
    stored(&mut c, &[("cache-control", &format!("max-age={huge}"))], T0);
    assert_eq!(state(&mut c, &none, T0 + 1_000_000), "fresh");
    assert_eq!(state(&mut c, &none, u64::MAX), "miss");
    let mut c = Cache::new();
    stored(
        &mut c,
        &[
            ("cache-control", "max-age=18446744073709551615"),
            ("etag", "\"x\""),
        ],
        u64::MAX - 5,
    );
    assert_eq!(state(&mut c, &none, u64::MAX), "fresh");
}

/// 4.2.2: with no explicit freshness, a tenth of the time since `Last-Modified`,
/// and (this crate's cap) no more than a day.
#[test]
fn heuristic_freshness_is_a_tenth_of_the_age_of_the_content() {
    let none = Headers::new();
    let mut c = Cache::new();
    stored(
        &mut c,
        &[("date", &date(T0)), ("last-modified", &date(T0 - 1000))],
        T0,
    );
    assert_eq!(state(&mut c, &none, T0 + 99), "fresh");
    assert_eq!(state(&mut c, &none, T0 + 100), "stale");
    let mut c = Cache::new();
    stored(
        &mut c,
        &[
            ("date", &date(T0)),
            ("last-modified", &date(T0 - 100 * 86_400)),
        ],
        T0,
    );
    assert_eq!(state(&mut c, &none, T0 + 86_399), "fresh");
    assert_eq!(state(&mut c, &none, T0 + 86_400), "stale");
}

/// 4.2.2: a heuristic needs a `Last-Modified` before `Date`; without one the
/// response is stale at once and, with nothing to validate it with, not kept (3).
#[test]
fn no_freshness_and_no_validator_is_not_stored() {
    let none = Headers::new();
    let mut c = Cache::new();
    assert_eq!(
        c.store(&get(URL, &none), ok(&[], "x"), T0, T0),
        Err(Refused::Useless)
    );
    assert!(c.is_empty());
    // A `Last-Modified` after `Date` gives no heuristic: stale at once, but it
    // is a validator, so it is kept to be revalidated.
    let after = [("date", date(T0)), ("last-modified", date(T0 + 5))];
    let after: Vec<(&str, &str)> = after.iter().map(|(a, b)| (*a, b.as_str())).collect();
    c.store(&get(URL, &none), ok(&after, "x"), T0, T0).unwrap();
    assert_eq!(state(&mut c, &none, T0), "stale");
}

/// 4.2.3: the age is the larger of the apparent age and the reported one plus
/// the time the exchange took, and grows with the time it has been held.
#[test]
fn the_age_follows_the_four_figures_of_4_2_3() {
    let none = Headers::new();
    let mut c = Cache::new();
    // Date is 30 s before it arrived (apparent age 30); Age says 10; the
    // exchange took 4 s (corrected 14). The larger, 30, starts the age.
    let r = ok(
        &[
            ("date", &date(T0 - 30)),
            ("age", "10"),
            ("cache-control", "max-age=1000"),
        ],
        "b",
    );
    c.store(&get(URL, &none), r, T0 - 4, T0).unwrap();
    let Lookup::Fresh(hit) = c.lookup(&get(URL, &none), T0 + 20) else {
        panic!()
    };
    assert_eq!(hit.age, 50);
    // The other way round: Age 100 and a 4 s exchange beat an apparent age of 0.
    let mut c = Cache::new();
    let r = ok(
        &[
            ("date", &date(T0)),
            ("age", "100"),
            ("cache-control", "max-age=1000"),
        ],
        "b",
    );
    c.store(&get(URL, &none), r, T0 - 4, T0).unwrap();
    let Lookup::Fresh(hit) = c.lookup(&get(URL, &none), T0 + 1) else {
        panic!()
    };
    assert_eq!(hit.age, 105);
    // A response already as old as its lifetime is stale.
    let mut c = Cache::new();
    stored(
        &mut c,
        &[
            ("age", "60"),
            ("cache-control", "max-age=60"),
            ("etag", "\"a\""),
        ],
        T0,
    );
    assert_eq!(state(&mut c, &none, T0), "stale");
}

/// An `Age` that is not a number counts as 0, and a missing or bad `Date`
/// is the time received (RFC 9110 6.6.1).
#[test]
fn a_bad_age_or_date_is_taken_as_nothing() {
    let none = Headers::new();
    for bad in ["x", "-1", "1e3", ""] {
        let mut c = Cache::new();
        stored(
            &mut c,
            &[
                ("age", bad),
                ("date", "never"),
                ("cache-control", "max-age=60"),
            ],
            T0,
        );
        let Lookup::Fresh(hit) = c.lookup(&get(URL, &none), T0 + 1) else {
            panic!("{bad:?}")
        };
        assert_eq!(hit.age, 1);
    }
}

/// 3 and 5.2.2.5: `no-store` in the response, 5.2.1.5 in the request: nothing kept.
#[test]
fn no_store_keeps_nothing() {
    let none = Headers::new();
    let mut c = Cache::new();
    for cc in [
        "no-store",
        "max-age=60, no-store",
        "NO-STORE",
        "max-age=60,no-store=\"x\"",
    ] {
        assert_eq!(
            c.store(&get(URL, &none), ok(&[("cache-control", cc)], "x"), T0, T0),
            Err(Refused::NoStore),
            "{cc:?}"
        );
    }
    let req = h(&[("cache-control", "no-store")]);
    assert_eq!(
        c.store(
            &get(URL, &req),
            ok(&[("cache-control", "max-age=60")], "x"),
            T0,
            T0
        ),
        Err(Refused::NoStore)
    );
    assert!(c.is_empty());
}

/// 3: only `GET`, and a status the cache may keep: not a partial or 304 one, not
/// one needing explicit freshness without it.
#[test]
fn method_and_status_decide_what_is_kept() {
    let none = Headers::new();
    let mut c = Cache::new();
    let fresh = [("cache-control", "max-age=60")];
    for m in ["POST", "HEAD", "get", "PUT", "DELETE"] {
        let r = Request {
            partition: &common::PART,
            method: m,
            url: URL,
            headers: &none,
        };
        assert_eq!(
            c.store(&r, ok(&fresh, "x"), T0, T0),
            Err(Refused::Method),
            "{m}"
        );
    }
    for status in [100, 101, 199, 206, 304, 600, 0, 99] {
        let r = Response {
            status,
            headers: h(&fresh),
            body: vec![],
        };
        assert_eq!(
            c.store(&get(URL, &none), r, T0, T0),
            Err(Refused::Status),
            "{status}"
        );
    }
    // 302 needs explicit freshness; 404 and 301 do not.
    let r = |status, hs: &[(&str, &str)]| Response {
        status,
        headers: h(hs),
        body: vec![],
    };
    assert_eq!(
        c.store(&get(URL, &none), r(302, &[("etag", "\"a\"")]), T0, T0),
        Err(Refused::Status)
    );
    assert!(c.store(&get(URL, &none), r(302, &fresh), T0, T0).is_ok());
    assert!(
        c.store(
            &get("https://example.test/b", &none),
            r(404, &[("etag", "\"a\"")]),
            T0,
            T0
        )
        .is_ok()
    );
    assert!(
        c.store(
            &get("https://example.test/c", &none),
            r(301, &[("last-modified", &date(T0 - 99))]),
            T0,
            T0
        )
        .is_ok()
    );
}

/// 4.1: `Vary` names request headers whose values pick the response; one URL
/// holds one response for each.
#[test]
fn vary_selects_the_stored_response() {
    let mut c = Cache::new();
    let en = h(&[("accept-language", "en")]);
    let fr = h(&[("accept-language", "fr")]);
    let none = Headers::new();
    let hdrs = [("vary", "Accept-Language"), ("cache-control", "max-age=60")];
    c.store(&get(URL, &en), ok(&hdrs, "english"), T0, T0)
        .unwrap();
    assert_eq!(state(&mut c, &en, T0), "fresh");
    assert_eq!(state(&mut c, &fr, T0), "miss");
    assert_eq!(state(&mut c, &none, T0), "miss");
    c.store(&get(URL, &fr), ok(&hdrs, "french"), T0, T0)
        .unwrap();
    assert_eq!(c.len(), 2);
    let Lookup::Fresh(hit) = c.lookup(&get(URL, &fr), T0) else {
        panic!()
    };
    assert_eq!(hit.response.body, b"french");
    let Lookup::Fresh(hit) = c.lookup(&get(URL, &en), T0) else {
        panic!()
    };
    assert_eq!(hit.response.body, b"english");
    // The same selection again replaces its variant, not adds one.
    c.store(&get(URL, &en), ok(&hdrs, "english 2"), T0 + 1, T0 + 1)
        .unwrap();
    assert_eq!(c.len(), 2);
}

/// 4.1: values compare after white space is normalized; header names do not
/// depend on case; a request without the field matches only a stored one without.
#[test]
fn vary_compares_normalized_values_and_absence() {
    let mut c = Cache::new();
    let a = h(&[("Accept-Encoding", "gzip,   br")]);
    let hdrs = [
        ("vary", "accept-encoding , ACCEPT-LANGUAGE"),
        ("cache-control", "max-age=60"),
    ];
    c.store(&get(URL, &a), ok(&hdrs, "x"), T0, T0).unwrap();
    assert_eq!(
        state(&mut c, &h(&[("accept-encoding", "gzip, br")]), T0),
        "fresh"
    );
    assert_eq!(
        state(&mut c, &h(&[("accept-encoding", "gzip,br")]), T0),
        "miss"
    );
    assert_eq!(
        state(
            &mut c,
            &h(&[("accept-encoding", "gzip, br"), ("accept-language", "en")]),
            T0
        ),
        "miss"
    );
}

/// 4.1: `Vary: *` never matches, so nothing is kept; neither is a `Vary` that
/// is not a list of field names.
#[test]
fn vary_star_and_a_bad_vary_are_not_stored() {
    let none = Headers::new();
    let mut c = Cache::new();
    for v in ["*", "accept, *", "a b", "\"accept\"", "accept;x"] {
        let hs = [("vary", v), ("cache-control", "max-age=60")];
        assert_eq!(
            c.store(&get(URL, &none), ok(&hs, "x"), T0, T0),
            Err(Refused::Vary),
            "{v:?}"
        );
    }
}

/// 5.2.2.4: `no-cache` in the response means validate before every use; with no
/// validator there is nothing to send, so it is a miss.
#[test]
fn response_no_cache_is_revalidated_every_time() {
    let none = Headers::new();
    let mut c = Cache::new();
    stored(
        &mut c,
        &[
            ("cache-control", "max-age=600, no-cache"),
            ("etag", "\"a\""),
        ],
        T0,
    );
    assert_eq!(state(&mut c, &none, T0), "stale");
    let mut c = Cache::new();
    let hs = [("cache-control", "max-age=600, no-cache")];
    assert_eq!(
        c.store(&get(URL, &none), ok(&hs, "x"), T0, T0),
        Err(Refused::Useless)
    );
}

/// 5.2.1: what the request asks for. `no-cache`, `Pragma: no-cache` (5.4, only
/// without `Cache-Control`), `max-age`, `min-fresh` and `max-stale`.
#[test]
fn request_directives_change_what_may_be_used() {
    let mut c = Cache::new();
    stored(
        &mut c,
        &[("cache-control", "max-age=100"), ("etag", "\"a\"")],
        T0,
    );
    let now = T0 + 40;
    let st = |c: &mut Cache, rq: &[(&str, &str)], now| state(c, &h(rq), now);
    assert_eq!(st(&mut c, &[], now), "fresh");
    assert_eq!(st(&mut c, &[("cache-control", "no-cache")], now), "stale");
    assert_eq!(st(&mut c, &[("pragma", "no-cache")], now), "stale");
    assert_eq!(
        st(
            &mut c,
            &[("pragma", "no-cache"), ("cache-control", "max-age=1000")],
            now
        ),
        "fresh"
    );
    assert_eq!(st(&mut c, &[("cache-control", "max-age=39")], now), "stale");
    assert_eq!(st(&mut c, &[("cache-control", "max-age=40")], now), "fresh");
    assert_eq!(
        st(&mut c, &[("cache-control", "min-fresh=60")], now),
        "fresh"
    );
    assert_eq!(
        st(&mut c, &[("cache-control", "min-fresh=61")], now),
        "stale"
    );
    // A request directive that does not parse is ignored.
    assert_eq!(
        st(&mut c, &[("cache-control", "max-age=x, min-fresh=")], now),
        "fresh"
    );
    // Stale by 20 seconds: max-stale accepts it, with a bound or without.
    let later = T0 + 120;
    assert_eq!(st(&mut c, &[], later), "stale");
    assert_eq!(
        st(&mut c, &[("cache-control", "max-stale")], later),
        "fresh"
    );
    assert_eq!(
        st(&mut c, &[("cache-control", "max-stale=20")], later),
        "fresh"
    );
    assert_eq!(
        st(&mut c, &[("cache-control", "max-stale=19")], later),
        "stale"
    );
}

/// 5.2.2.2: a response that says `must-revalidate` is not used stale, whatever
/// the request's `max-stale` says.
#[test]
fn must_revalidate_ends_max_stale() {
    let mut c = Cache::new();
    stored(
        &mut c,
        &[
            ("cache-control", "max-age=10, must-revalidate"),
            ("etag", "\"a\""),
        ],
        T0,
    );
    let any = h(&[("cache-control", "max-stale")]);
    assert_eq!(state(&mut c, &any, T0 + 100), "stale");
    let mut c = Cache::new();
    stored(
        &mut c,
        &[("cache-control", "max-age=10"), ("etag", "\"a\"")],
        T0,
    );
    assert_eq!(state(&mut c, &any, T0 + 100), "fresh");
}

/// 4.3.1: a stale response is revalidated with its validators, as they were sent.
#[test]
fn a_stale_response_is_sent_with_its_validators() {
    let none = Headers::new();
    let lm = date(T0 - 5000);
    let mut c = Cache::new();
    stored(
        &mut c,
        &[
            ("cache-control", "max-age=1"),
            ("etag", "W/\"v1\""),
            ("last-modified", &lm),
        ],
        T0,
    );
    let Lookup::Stale { conditional, .. } = c.lookup(&get(URL, &none), T0 + 5) else {
        panic!()
    };
    assert_eq!(
        conditional,
        vec![
            ("if-none-match", "W/\"v1\"".to_string()),
            ("if-modified-since", lm.clone())
        ]
    );
    // A validator that is not well formed is not sent; with none, a miss.
    for bad in ["v1", "\"v1", "W/v1", "\"a\"b\"", "\"a b\""] {
        let mut c = Cache::new();
        stored(
            &mut c,
            &[
                ("cache-control", "max-age=1"),
                ("etag", bad),
                ("last-modified", "yesterday"),
            ],
            T0,
        );
        assert_eq!(state(&mut c, &none, T0 + 5), "miss", "{bad:?}");
    }
}

/// 4.3.4: a 304 refreshes the stored response: its header lines replace the
/// stored ones but not those that describe the body, and the age starts over.
#[test]
fn a_304_freshens_what_is_stored() {
    let none = Headers::new();
    let mut c = Cache::new();
    stored(
        &mut c,
        &[
            ("cache-control", "max-age=10"),
            ("etag", "\"v1\""),
            ("content-length", "4"),
            ("content-encoding", "gzip"),
            ("x-kept", "1"),
        ],
        T0,
    );
    let Lookup::Stale { handle, .. } = c.lookup(&get(URL, &none), T0 + 50) else {
        panic!()
    };
    let nm = h(&[
        ("cache-control", "max-age=1000"),
        ("etag", "W/\"v1\""),
        ("content-length", "0"),
        ("content-encoding", "br"),
        ("connection", "close"),
        ("x-new", "2"),
    ]);
    c.freshen(handle, &nm, T0 + 50, T0 + 50).unwrap();
    let Lookup::Fresh(hit) = c.lookup(&get(URL, &none), T0 + 60) else {
        panic!()
    };
    assert_eq!(hit.age, 10);
    let r = hit.response;
    assert_eq!(r.body, b"body");
    assert_eq!(r.headers.first("content-length"), Some("4"));
    assert_eq!(r.headers.first("content-encoding"), Some("gzip"));
    assert_eq!(r.headers.first("cache-control"), Some("max-age=1000"));
    assert_eq!(r.headers.first("x-kept"), Some("1"));
    assert_eq!(r.headers.first("x-new"), Some("2"));
    assert!(!r.headers.contains("connection"));
}

/// 4.3.4: a 304 whose `ETag` is another's does not update this response; one
/// that says `no-store` removes it.
#[test]
fn a_304_for_another_response_or_with_no_store_does_not_freshen() {
    let none = Headers::new();
    let mut c = Cache::new();
    stored(
        &mut c,
        &[("cache-control", "max-age=1"), ("etag", "\"v1\"")],
        T0,
    );
    let Lookup::Stale { handle, .. } = c.lookup(&get(URL, &none), T0 + 9) else {
        panic!()
    };
    assert_eq!(
        c.freshen(handle, &h(&[("etag", "\"v2\"")]), T0 + 9, T0 + 9),
        Err(Freshen::Mismatch)
    );
    assert_eq!(state(&mut c, &none, T0 + 9), "stale");
    assert_eq!(
        c.freshen(handle, &h(&[("cache-control", "no-store")]), T0 + 9, T0 + 9),
        Err(Freshen::NoStore)
    );
    assert!(c.is_empty());
    assert_eq!(
        c.freshen(handle, &Headers::new(), T0, T0),
        Err(Freshen::Gone)
    );
}

/// 4.4: an unsafe request that succeeded invalidates its target, and the
/// `Location` and `Content-Location` it names only on the same origin.
#[test]
fn an_unsafe_method_invalidates_what_it_changed() {
    let none = Headers::new();
    let fresh = [("cache-control", "max-age=600")];
    let urls = [
        "https://example.test/a",
        "https://example.test/b",
        "https://example.test/c",
        "https://other.test/a",
        "http://example.test/a",
    ];
    let fill = |c: &mut Cache| {
        for u in urls {
            c.store(&get(u, &none), ok(&fresh, "x"), T0, T0).unwrap();
        }
    };
    let mut c = Cache::new();
    fill(&mut c);
    // A failed or safe request invalidates nothing.
    c.invalidate("POST", URL, 500, &none);
    c.invalidate("POST", URL, 404, &none);
    c.invalidate("GET", URL, 200, &none);
    c.invalidate("HEAD", URL, 200, &none);
    assert_eq!(c.len(), 5);
    let reply = h(&[
        ("location", "/b"),
        ("content-location", "https://other.test/a"),
    ]);
    c.invalidate("POST", "https://example.test/a#frag", 201, &reply);
    assert_eq!(c.len(), 3);
    assert_eq!(state(&mut c, &none, T0), "miss");
    // The other host's and the other scheme's stay.
    let other = Request {
        partition: &common::PART,
        method: "GET",
        url: "https://other.test/a",
        headers: &none,
    };
    assert!(matches!(c.lookup(&other, T0), Lookup::Fresh(_)));
    let mut c = Cache::new();
    fill(&mut c);
    c.invalidate("DELETE", URL, 204, &h(&[("location", "//other.test/a")]));
    assert_eq!(c.len(), 4);
    c.invalidate(
        "PATCH",
        URL,
        399,
        &h(&[("location", "https://example.test/c")]),
    );
    assert_eq!(c.len(), 3);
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

/// A fragment is not part of the key (RFC 9111 2); a URL that is not one is refused.
#[test]
fn the_key_is_the_url_without_its_fragment() {
    let none = Headers::new();
    let mut c = Cache::new();
    let fresh = [("cache-control", "max-age=60")];
    c.store(
        &get("https://example.test/a#x", &none),
        ok(&fresh, "x"),
        T0,
        T0,
    )
    .unwrap();
    assert_eq!(state(&mut c, &none, T0), "fresh");
    for bad in [
        "",
        "/a",
        "https://",
        "https://exa mple/",
        "https://h/\u{0}",
        "https://h:99999/",
    ] {
        assert_eq!(
            c.store(&get(bad, &none), ok(&fresh, "x"), T0, T0),
            Err(Refused::Url),
            "{bad:?}"
        );
    }
    let long = format!("https://example.test/{}", "a".repeat(9000));
    assert_eq!(
        c.store(&get(&long, &none), ok(&fresh, "x"), T0, T0),
        Err(Refused::Url)
    );
}

/// 4: when two responses are for the same request, the later `Date` is the one
/// kept; an older answer that arrives late does not replace it.
#[test]
fn an_older_response_does_not_replace_a_newer_one() {
    let none = Headers::new();
    let mut c = Cache::new();
    let hs = |t: u64| {
        vec![
            ("cache-control", "max-age=600".to_string()),
            ("date", date(t)),
        ]
    };
    let put = |c: &mut Cache, t: u64, body: &str| {
        let hs = hs(t);
        let pairs: Vec<(&str, &str)> = hs.iter().map(|(a, b)| (*a, b.as_str())).collect();
        c.store(&get(URL, &none), ok(&pairs, body), t, t)
    };
    put(&mut c, T0 + 10, "new").unwrap();
    assert_eq!(put(&mut c, T0, "old"), Err(Refused::Older));
    let Lookup::Fresh(hit) = c.lookup(&get(URL, &none), T0 + 11) else {
        panic!()
    };
    assert_eq!(hit.response.body, b"new");
}
