//! Bad input: nothing panics (the test profile checks overflow), nothing grows
//! without bound, and what an opaque response is never leaks.
mod common;
use common::{Rng, T0, date, h};
use webnet::cache::{Cache, Limits, Lookup, Request as CacheRequest, Response};
use webnet::cors::preflight::{
    PreflightCache, check_preflight, needs_preflight, unsafe_header_names,
};
use webnet::cors::{Credentials, Filtered, Mode, Request, finish};
use webnet::headers::{self, DELTA_MAX, MAX_HEADERS, MAX_MEMBERS, MAX_VALUE};
use webnet::hsts::{self, MAX_AGE_CAP, Store};
use webnet::origin::{Origin, parse_url, same_origin};
use webnet::{Headers, date as httpdate};

const ROUNDS: usize = 4000;

#[test]
fn the_grammars_read_any_text_without_panicking() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for _ in 0..ROUNDS {
        let n = rng.below(200);
        let s = rng.text(n);
        assert!(headers::split_list(&s).unwrap_or_default().len() <= MAX_MEMBERS);
        let _ = headers::directives(&s);
        let _ = headers::unquote(&s);
        if let Some(d) = headers::delta_seconds(&s) {
            assert!(d <= DELTA_MAX);
        }
        let _ = httpdate::parse(&s, rng.next());
        if let Ok(p) = hsts::parse(&s) {
            assert!(p.max_age <= MAX_AGE_CAP);
        }
        let _ = hsts::normalize_host(&s);
        let _ = parse_url(&s);
        let _ = parse_url(&format!("https://{s}/"));
        let _ = parse_url(&format!("http://h:{s}/"));
        let _ = Origin::of(&s);
    }
}

/// An origin that serializes reads back as the same origin.
#[test]
fn a_serialized_origin_is_the_same_origin_again() {
    let mut rng = Rng(7);
    for _ in 0..ROUNDS {
        let host = rng.text(8);
        let url = format!("https://{host}:{}/p", rng.below(70_000));
        let o = Origin::of(&url);
        if let Origin::Tuple { .. } = o {
            assert!(same_origin(&o, &Origin::of(&o.serialize())), "{url}");
        }
    }
}

#[test]
fn huge_and_nasty_values_are_refused_or_bounded() {
    let mut hs = Headers::new();
    assert!(hs.push("x", &"a".repeat(MAX_VALUE)).is_ok());
    assert!(hs.push("x", &"a".repeat(MAX_VALUE + 1)).is_err());
    assert!(hs.push("x", &"a".repeat(1 << 22)).is_err());
    for bad in ["a\r\nb", "a\nb", "a\0b", "a\u{7f}", "\u{1b}[0m"] {
        assert!(hs.push("x", bad).is_err(), "{bad:?}");
    }
    for bad in ["", "a b", "a:b", "é", "a\r", "(", "a/b"] {
        assert!(hs.push(bad, "v").is_err(), "{bad:?}");
    }
    assert_eq!(hs.len(), 1);
    for _ in 0..MAX_HEADERS * 2 {
        let _ = hs.push("y", "1");
    }
    assert_eq!(hs.len(), MAX_HEADERS);
    // Long, nested, unterminated and repeated: read in a line's length.
    for s in [
        "a,".repeat(1 << 18),
        "\"".repeat(1 << 18),
        "\\".repeat(1 << 18),
        format!("\"{}", "\\\"".repeat(1 << 17)),
        ",".repeat(1 << 20),
        "=".repeat(1 << 18),
        "a=".repeat(1 << 17),
        ";".repeat(1 << 18),
        "9".repeat(1 << 20),
        "max-age=".repeat(1 << 15),
    ] {
        assert!(headers::split_list(&s).unwrap_or_default().len() <= MAX_MEMBERS);
        let _ = headers::directives(&s);
        let _ = hsts::parse(&s);
        let _ = headers::delta_seconds(&s);
        let _ = httpdate::parse(&s, 0);
        let _ = parse_url(&s);
        let _ = headers::unquote(&s);
    }
    assert_eq!(
        headers::delta_seconds(&"9".repeat(1 << 20)),
        Some(DELTA_MAX)
    );
}

fn random_headers(rng: &mut Rng) -> Headers {
    const NAMES: &[&str] = &[
        "cache-control",
        "expires",
        "date",
        "age",
        "etag",
        "last-modified",
        "vary",
        "pragma",
        "strict-transport-security",
        "access-control-allow-origin",
        "access-control-allow-credentials",
        "access-control-allow-methods",
        "access-control-allow-headers",
        "access-control-expose-headers",
        "access-control-max-age",
        "cross-origin-resource-policy",
        "location",
        "content-length",
        "connection",
        "set-cookie",
        "x-a",
    ];
    let mut out = Headers::new();
    for _ in 0..rng.below(8) {
        let n = rng.below(40);
        let value = match rng.below(4) {
            0 => rng.text(n),
            1 => format!("max-age={}", rng.next()),
            2 => date(rng.next() % 4_000_000_000),
            _ => format!("{}, {}", rng.text(6), rng.text(6)),
        };
        let _ = out.push(NAMES[rng.below(NAMES.len())], &value);
    }
    out
}

/// A cache fed any response and asked any request stays inside its bounds and
/// answers without a panic, whatever times it is given.
#[test]
fn the_cache_takes_any_response_and_any_time() {
    let mut rng = Rng(42);
    let limits = Limits {
        entries: 8,
        bytes: 4096,
        entry: 1024,
        variants: 3,
    };
    let mut c = Cache::with_limits(limits);
    let times = [0, 1, T0, u64::MAX / 2, u64::MAX - 1, u64::MAX];
    for i in 0..ROUNDS {
        let rq = random_headers(&mut rng);
        let url = format!("https://h{}.test/{}", rng.below(4), rng.below(3));
        let (t1, t2) = (times[rng.below(times.len())], times[rng.below(times.len())]);
        let resp = Response {
            status: [200, 301, 404, 206, 304, 500, 0, 999][rng.below(8)],
            headers: random_headers(&mut rng),
            body: vec![0; rng.below(600)],
        };
        let _ = c.store(
            &CacheRequest {
                partition: &common::PART,
                method: "GET",
                url: &url,
                headers: &rq,
            },
            resp,
            t1,
            t2,
        );
        let now = times[rng.below(times.len())];
        if let Lookup::Stale { handle, .. } = c.lookup(
            &CacheRequest {
                partition: &common::PART,
                method: "GET",
                url: &url,
                headers: &rq,
            },
            now,
        ) {
            let _ = c.freshen(handle, &random_headers(&mut rng), t1, t2);
        }
        if i % 7 == 0 {
            c.invalidate("POST", &url, 200, &random_headers(&mut rng));
        }
        assert!(
            c.len() <= limits.entries && c.bytes() <= limits.bytes,
            "{} {}",
            c.len(),
            c.bytes()
        );
    }
}

#[test]
fn the_hsts_store_takes_any_header_and_stays_bounded() {
    let mut rng = Rng(99);
    let mut s = Store::new();
    for _ in 0..ROUNDS {
        let n = rng.below(60);
        let host = if rng.below(3) == 0 {
            rng.text(n)
        } else {
            format!("h{}.test", rng.below(3000))
        };
        let hs = random_headers(&mut rng);
        let _ = s.note(
            &host,
            &hs,
            rng.below(8) != 0,
            rng.below(8) == 0,
            rng.next() >> 2,
        );
        let _ = s.is_known(&host, rng.next());
        let _ = hsts::upgrade_url(&s, &format!("http://{host}/"), rng.next());
        assert!(s.len() <= hsts::MAX_HOSTS);
    }
    // A time at the end of the range does not overflow a policy's end.
    let sts = h(&[("strict-transport-security", "max-age=99999999999")]);
    s.note("late.test", &sts, true, false, u64::MAX - 10)
        .unwrap();
    assert!(s.is_known("late.test", u64::MAX - 10));
}

/// Anything the page and the server send leaves the page with a refusal, an
/// exposed response with no cookie, or an opaque one with nothing in it.
#[test]
fn a_response_is_filtered_whatever_it_says() {
    let mut rng = Rng(5);
    let origins = ["https://app.test", "http://app.test", "https://api.test"];
    for _ in 0..ROUNDS {
        let mode = [Mode::SameOrigin, Mode::NoCors, Mode::Cors, Mode::Navigate][rng.below(4)];
        let cred = [
            Credentials::Omit,
            Credentials::SameOrigin,
            Credentials::Include,
        ][rng.below(3)];
        let Ok(r) = Request::new(
            Origin::of(origins[rng.below(3)]),
            ["GET", "POST", "PUT", "patch", "TRACE"][rng.below(5)],
            [
                "https://app.test/x",
                "https://api.test/x",
                "http://api.test:81/x",
                "data:x",
            ][rng.below(4)],
            mode,
            cred,
            &[("x-a", "1")],
        ) else {
            continue;
        };
        let resp = random_headers(&mut rng);
        let had_cookie = resp.contains("set-cookie");
        let secret = "SECRET-BODY";
        match finish(&r, 200, resp, secret.as_bytes().to_vec()) {
            Ok(Filtered::Opaque) => {
                let out = Filtered::Opaque;
                assert!(out.headers().is_none() && out.body().is_none() && out.status() == 0);
            }
            Ok(out) => {
                assert!(!out.headers().unwrap().contains("set-cookie") || !had_cookie);
                assert!(!out.headers().unwrap().contains("set-cookie2"));
            }
            Err(_) => {}
        }
        let _ = needs_preflight(&r);
        let _ = unsafe_header_names(r.headers());
        let pre = random_headers(&mut rng);
        let _ = check_preflight(&r, [200, 204, 404, 0, 999][rng.below(5)], &pre);
        let mut moved = r.clone();
        let _ = moved.redirect(
            [301, 302, 303, 307, 200][rng.below(5)],
            &h(&[
                ("location", &rng.text(30)),
                ("access-control-allow-origin", "*"),
            ]),
        );
        let _ = finish(&moved, 200, random_headers(&mut rng), vec![]);
        let _ = r.origin_header();
    }
}

/// An opaque response is the same value whatever it came from: nothing of the
/// response is in it, so nothing of the response can come out.
#[test]
fn an_opaque_response_is_one_value_whatever_it_came_from() {
    let r = Request::new(
        Origin::of("https://app.test"),
        "GET",
        "https://api.test/x",
        Mode::NoCors,
        Credentials::Include,
        &[],
    )
    .unwrap();
    let a = finish(
        &r,
        200,
        h(&[("x-a", "1"), ("content-type", "text/html")]),
        b"AAAA".to_vec(),
    )
    .unwrap();
    let b = finish(&r, 500, h(&[]), vec![]).unwrap();
    assert_eq!(a, b);
    assert_eq!(format!("{a:?}"), format!("{b:?}"));
}

#[test]
fn the_preflight_cache_takes_any_time() {
    let mut rng = Rng(11);
    let mut c = PreflightCache::new();
    let r = Request::new(
        Origin::of("https://app.test"),
        "PUT",
        "https://api.test/x",
        Mode::Cors,
        Credentials::Omit,
        &[("x-a", "1")],
    )
    .unwrap();
    let ok = h(&[
        ("access-control-allow-origin", "https://app.test"),
        ("access-control-allow-methods", "PUT"),
        ("access-control-allow-headers", "x-a"),
        ("access-control-max-age", "99999999999999"),
    ]);
    let permit = check_preflight(&r, 204, &ok).unwrap();
    for _ in 0..1000 {
        let now = [0, u64::MAX, u64::MAX - 1, rng.next()][rng.below(4)];
        c.insert(&common::PART, &r, permit.clone(), now);
        let _ = c.allows(&common::PART, &r, rng.next());
    }
}
