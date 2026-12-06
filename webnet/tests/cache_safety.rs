//! RFC 9111 where a mistake is a leak: partitions, what a 304 may change, and
//! headers that must be judged as they were received.
mod common;
use common::{OTHER, PART, T0, date, h};
use webnet::Headers;
use webnet::cache::{Cache, Freshen, Limits, Lookup, Refused, Request, Response};
use webnet::origin::{Origin, Partition};

const URL: &str = "https://api.test/data";

fn req<'a>(p: &'a Partition, headers: &'a Headers) -> Request<'a> {
    Request {
        partition: p,
        method: "GET",
        url: URL,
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

fn state(c: &mut Cache, p: &Partition, rq: &Headers, now: u64) -> &'static str {
    match c.lookup(&req(p, rq), now) {
        Lookup::Miss => "miss",
        Lookup::Fresh(_) => "fresh",
        Lookup::Stale { .. } => "stale",
    }
}

/// HIGH 4: a response stored for one site's pages is not served to another's.
#[test]
fn one_sites_response_is_not_served_to_another() {
    let none = Headers::new();
    let mut c = Cache::new();
    let private = [
        ("cache-control", "private, max-age=300"),
        ("access-control-allow-origin", "*"),
    ];
    c.store(&req(&PART, &none), ok(&private, "alice's data"), T0, T0)
        .unwrap();
    assert_eq!(state(&mut c, &PART, &none, T0 + 1), "fresh");
    assert_eq!(state(&mut c, &OTHER, &none, T0 + 1), "miss");
    // The same page framed by another site is another partition.
    let top = Origin::of("https://evil.test");
    let framed = Partition::new(&top, &Origin::of("https://app.test")).unwrap();
    assert_eq!(state(&mut c, &framed, &none, T0 + 1), "miss");
    // Each keeps its own copy of the one URL, and a 304 freshens its own.
    c.store(&req(&OTHER, &none), ok(&private, "evil's data"), T0, T0)
        .unwrap();
    assert_eq!(c.len(), 2);
    let Lookup::Fresh(hit) = c.lookup(&req(&OTHER, &none), T0) else {
        panic!()
    };
    assert_eq!(hit.response.body, b"evil's data");
    let Lookup::Fresh(hit) = c.lookup(&req(&PART, &none), T0) else {
        panic!()
    };
    assert_eq!(hit.response.body, b"alice's data");
    // An unsafe request invalidates for every partition: removing more is safe.
    c.invalidate("POST", URL, 200, &Headers::new());
    assert!(c.is_empty());
}

/// There is no partition for an opaque origin, so nothing is stored for one.
#[test]
fn an_opaque_origin_has_no_partition() {
    let o = Origin::of("https://app.test");
    assert!(Partition::new(&Origin::Opaque, &o).is_none());
    assert!(Partition::new(&o, &Origin::Opaque).is_none());
    assert!(Partition::new(&Origin::Opaque, &Origin::Opaque).is_none());
    assert_ne!(PART.as_str(), OTHER.as_str());
}

fn two_variants(c: &mut Cache) -> (webnet::cache::Handle, webnet::cache::Handle) {
    let en = h(&[("accept-language", "en")]);
    let fr = h(&[("accept-language", "fr")]);
    let base = [("vary", "accept-language"), ("cache-control", "max-age=1")];
    let with = |tag: &'static str| {
        let mut v = base.to_vec();
        v.push(("etag", tag));
        v
    };
    let a = c
        .store(&req(&PART, &en), ok(&with("\"en\""), "e"), T0, T0)
        .unwrap();
    let b = c
        .store(&req(&PART, &fr), ok(&with("\"fr\""), "f"), T0, T0)
        .unwrap();
    (a, b)
}

/// LOW 14, RFC 9111 4.3.4: the 304's validator picks the stored response.
#[test]
fn a_304_updates_only_the_response_its_validator_names() {
    let mut c = Cache::new();
    let (en, fr) = two_variants(&mut c);
    let later = T0 + 50;
    // A strong tag: the one with the same strong tag, no other.
    assert_eq!(
        c.freshen(en, &h(&[("etag", "\"fr\"")]), later, later),
        Err(Freshen::Mismatch)
    );
    assert_eq!(
        c.freshen(en, &h(&[("etag", "W/\"en\"")]), later, later),
        Ok(())
    );
    assert_eq!(
        c.freshen(fr, &h(&[("etag", "\"fr\"")]), later, later),
        Ok(())
    );
    // A weak tag matches a stored one weakly; a strong one is compared exactly.
    let mut c = Cache::new();
    let weak = [("cache-control", "max-age=1"), ("etag", "W/\"w\"")];
    let none = Headers::new();
    let w = c.store(&req(&PART, &none), ok(&weak, "x"), T0, T0).unwrap();
    assert_eq!(
        c.freshen(w, &h(&[("etag", "\"w\"")]), later, later),
        Err(Freshen::Mismatch)
    );
    assert_eq!(
        c.freshen(w, &h(&[("etag", "W/\"w\"")]), later, later),
        Ok(())
    );
    assert_eq!(
        c.freshen(w, &h(&[("etag", "W/\"v\"")]), later, later),
        Err(Freshen::Mismatch)
    );
    // No tag: `Last-Modified` selects, if it is the stored one's.
    let lm = date(T0 - 1000);
    let with_lm = [
        ("cache-control", "max-age=1"),
        ("last-modified", lm.as_str()),
    ];
    let mut c = Cache::new();
    let id = c
        .store(&req(&PART, &none), ok(&with_lm, "x"), T0, T0)
        .unwrap();
    let other_lm = date(T0 - 2000);
    assert_eq!(
        c.freshen(id, &h(&[("last-modified", &other_lm)]), later, later),
        Err(Freshen::Mismatch)
    );
    assert_eq!(
        c.freshen(id, &h(&[("last-modified", &lm)]), later, later),
        Ok(())
    );
    // No validator in the 304 (RFC 9111 4.3.4): only a stored response that has
    // none either, and is the only one for the URL, is selected.
    let mut c = Cache::new();
    let (en, _) = two_variants(&mut c);
    assert_eq!(
        c.freshen(en, &h(&[("x", "1")]), later, later),
        Err(Freshen::Mismatch)
    );
    // One response, but it has a validator: not selected by a 304 with none.
    let mut c = Cache::new();
    let id = c.store(&req(&PART, &none), ok(&weak, "x"), T0, T0).unwrap();
    assert_eq!(
        c.freshen(id, &h(&[("x", "1")]), later, later),
        Err(Freshen::Mismatch)
    );
    // One response, no validator: selected.
    let bare = [("cache-control", "max-age=1")];
    let mut c = Cache::new();
    let id = c.store(&req(&PART, &none), ok(&bare, "x"), T0, T0).unwrap();
    assert_eq!(c.freshen(id, &h(&[("x", "1")]), later, later), Ok(()));
    // Two of them, in two partitions, do not make one of them "the only one":
    // each partition counts its own.
    let mut c = Cache::new();
    let id = c.store(&req(&PART, &none), ok(&bare, "x"), T0, T0).unwrap();
    c.store(&req(&OTHER, &none), ok(&bare, "x"), T0, T0)
        .unwrap();
    assert_eq!(c.freshen(id, &h(&[("x", "1")]), later, later), Ok(()));
    // But two variants in one partition are not unique.
    let mut c = Cache::new();
    let vary = [("vary", "accept-language"), ("cache-control", "max-age=1")];
    let en = h(&[("accept-language", "en")]);
    let fr = h(&[("accept-language", "fr")]);
    let id = c.store(&req(&PART, &en), ok(&vary, "e"), T0, T0).unwrap();
    c.store(&req(&PART, &fr), ok(&vary, "f"), T0, T0).unwrap();
    assert_eq!(
        c.freshen(id, &h(&[("x", "1")]), later, later),
        Err(Freshen::Mismatch)
    );
}

/// LOW 13: a 304 that changes what the response varies on drops it.
#[test]
fn a_304_cannot_change_vary() {
    let none = Headers::new();
    let en = h(&[("accept-language", "en")]);
    let stored = [
        ("vary", "accept-language"),
        ("cache-control", "max-age=1"),
        ("etag", "\"a\""),
    ];
    for vary in [
        "accept-encoding",
        "*",
        "accept-language, accept-encoding",
        "a b",
    ] {
        let mut c = Cache::new();
        let id = c.store(&req(&PART, &en), ok(&stored, "x"), T0, T0).unwrap();
        let nm = h(&[("etag", "\"a\""), ("vary", vary)]);
        assert_eq!(
            c.freshen(id, &nm, T0 + 5, T0 + 5),
            Err(Freshen::Vary),
            "{vary}"
        );
        assert!(c.is_empty(), "{vary}");
    }
    // The same Vary, in another case and order, is fine; none keeps the stored.
    let mut c = Cache::new();
    let id = c.store(&req(&PART, &en), ok(&stored, "x"), T0, T0).unwrap();
    assert_eq!(
        c.freshen(
            id,
            &h(&[("etag", "\"a\""), ("vary", "Accept-Language")]),
            T0 + 5,
            T0 + 5
        ),
        Ok(())
    );
    assert_eq!(
        c.freshen(id, &h(&[("etag", "\"a\"")]), T0 + 6, T0 + 6),
        Ok(())
    );
    let _ = none;
}

/// MEDIUM 11: a 304 cannot grow the cache past what it may hold.
#[test]
fn a_304_is_held_to_the_limits() {
    let none = Headers::new();
    let limits = Limits {
        entries: 8,
        bytes: 2000,
        entry: 1500,
        variants: 2,
    };
    let stored = [("cache-control", "max-age=1"), ("etag", "\"a\"")];
    let big = "x".repeat(2000);
    // One entry over its limit: removed.
    let mut c = Cache::with_limits(limits);
    let id = c
        .store(&req(&PART, &none), ok(&stored, "b"), T0, T0)
        .unwrap();
    let nm = h(&[("etag", "\"a\""), ("x-big", &big)]);
    assert_eq!(c.freshen(id, &nm, T0 + 5, T0 + 5), Err(Freshen::Size));
    assert!(c.is_empty());
    assert_eq!(c.bytes(), 0);
    // The total over its limit: the others go, least recently used first.
    let mut c = Cache::with_limits(limits);
    let urls: Vec<String> = (0..3).map(|n| format!("https://api.test/{n}")).collect();
    let mut ids = Vec::new();
    for u in &urls {
        let r = Request {
            partition: &PART,
            method: "GET",
            url: u,
            headers: &none,
        };
        ids.push(c.store(&r, ok(&stored, &"y".repeat(500)), T0, T0).unwrap());
    }
    let grow = h(&[("etag", "\"a\""), ("x-more", &"z".repeat(700))]);
    c.freshen(ids[2], &grow, T0 + 5, T0 + 5).unwrap();
    assert!(c.bytes() <= limits.bytes, "{}", c.bytes());
    assert!(c.len() < 3);
    // The one freshened is kept.
    let r = Request {
        partition: &PART,
        method: "GET",
        url: &urls[2],
        headers: &none,
    };
    assert!(matches!(c.lookup(&r, T0 + 5), Lookup::Fresh(_)));
}

/// LOW 15: `no-store` is read on the lines as received: `Connection:
/// cache-control` does not hide it.
#[test]
fn connection_cannot_hide_no_store() {
    let none = Headers::new();
    let mut c = Cache::new();
    let hidden = [
        ("connection", "cache-control"),
        ("cache-control", "no-store"),
    ];
    assert_eq!(
        c.store(&req(&PART, &none), ok(&hidden, "x"), T0, T0),
        Err(Refused::NoStore)
    );
    assert!(c.is_empty());
    // And on a 304.
    let stored = [("cache-control", "max-age=1"), ("etag", "\"a\"")];
    let id = c
        .store(&req(&PART, &none), ok(&stored, "x"), T0, T0)
        .unwrap();
    let nm = h(&[
        ("etag", "\"a\""),
        ("connection", "cache-control"),
        ("cache-control", "no-store"),
    ]);
    assert_eq!(c.freshen(id, &nm, T0 + 5, T0 + 5), Err(Freshen::NoStore));
    assert!(c.is_empty());
}

/// LOW 16: a list too long to read whole is not read as a shorter one.
#[test]
fn a_list_too_long_to_read_is_not_read_short() {
    let none = Headers::new();
    let many = |last: &str| format!("{}{last}", "a, ".repeat(200));
    let mut c = Cache::new();
    let cc = many("no-store");
    let hs = [("cache-control", cc.as_str()), ("etag", "\"a\"")];
    assert_eq!(
        c.store(&req(&PART, &none), ok(&hs, "x"), T0, T0),
        Err(Refused::TooMany)
    );
    let vary = many("accept");
    let hs = [("vary", vary.as_str()), ("cache-control", "max-age=60")];
    assert_eq!(
        c.store(&req(&PART, &none), ok(&hs, "x"), T0, T0),
        Err(Refused::Vary)
    );
    let long_req = h(&[("cache-control", &many("no-store"))]);
    assert_eq!(
        c.store(
            &req(&PART, &long_req),
            ok(&[("cache-control", "max-age=60")], "x"),
            T0,
            T0
        ),
        Err(Refused::TooMany)
    );
    // A request's too long `Cache-Control` is read as `no-cache`: validate.
    let id = c.store(
        &req(&PART, &none),
        ok(&[("cache-control", "max-age=600"), ("etag", "\"a\"")], "x"),
        T0,
        T0,
    );
    assert!(id.is_ok());
    assert_eq!(state(&mut c, &PART, &none, T0 + 1), "fresh");
    assert_eq!(state(&mut c, &PART, &long_req, T0 + 1), "stale");
}

/// LOW 17: a stored `Date` after the time the response was received is no later
/// than it, so it cannot claim to be newer than every response after it.
#[test]
fn a_date_in_the_future_does_not_win_forever() {
    let none = Headers::new();
    let mut c = Cache::new();
    let future = date(T0 + 10 * 365 * 86_400);
    let hs = [("cache-control", "max-age=600"), ("date", future.as_str())];
    c.store(&req(&PART, &none), ok(&hs, "claims the future"), T0, T0)
        .unwrap();
    let now = date(T0 + 5);
    let hs = [("cache-control", "max-age=600"), ("date", now.as_str())];
    let stored = c.store(&req(&PART, &none), ok(&hs, "newer"), T0 + 5, T0 + 5);
    assert!(stored.is_ok(), "{stored:?}");
    let Lookup::Fresh(hit) = c.lookup(&req(&PART, &none), T0 + 6) else {
        panic!()
    };
    assert_eq!(hit.response.body, b"newer");
}

/// LOW F: `Vary` and the validators are read as received: a `Connection` that
/// names them neither takes them away nor changes which request gets the response.
#[test]
fn connection_cannot_hide_vary_or_a_validator() {
    let en = h(&[("accept-language", "en")]);
    let fr = h(&[("accept-language", "fr")]);
    let mut c = Cache::new();
    let hs = [
        ("connection", "vary, etag, cache-control"),
        ("vary", "accept-language"),
        ("etag", "\"a\""),
        ("cache-control", "max-age=1"),
    ];
    c.store(&req(&PART, &en), ok(&hs, "english"), T0, T0)
        .unwrap();
    // Served to the same request, not to another that the `Vary` tells apart.
    assert_eq!(state(&mut c, &PART, &en, T0), "fresh");
    assert_eq!(state(&mut c, &PART, &fr, T0), "miss");
    // And it can be revalidated: the `ETag` is still there to send.
    let Lookup::Stale { conditional, .. } = c.lookup(&req(&PART, &en), T0 + 5) else {
        panic!()
    };
    assert_eq!(conditional, vec![("if-none-match", "\"a\"".to_string())]);
    // A response whose only validator is one a `Connection` names is stored to
    // be revalidated, as the lines said it had one.
    let mut c = Cache::new();
    let none = Headers::new();
    let hs = [
        ("connection", "etag"),
        ("etag", "\"a\""),
        ("cache-control", "max-age=0"),
    ];
    assert!(c.store(&req(&PART, &none), ok(&hs, "x"), T0, T0).is_ok());
}
