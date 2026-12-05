//! The Fetch standard's CORS preflight and its cache, the `Origin` header and redirects.
mod common;
use common::{OTHER, PART, h};
use webnet::cors::preflight::{
    self, DEFAULT_MAX_AGE, MAX_AGE_CAP, PreflightCache, check_preflight, preflight_request,
};
use webnet::cors::{Credentials, Mode, Refusal, Request};
use webnet::origin::Origin;

const PAGE: &str = "https://app.test";
const API: &str = "https://api.test/data";

fn page() -> Origin {
    Origin::of(PAGE)
}

fn req(mode: Mode, cred: Credentials, method: &str, url: &str, hs: &[(&str, &str)]) -> Request {
    Request::new(page(), method, url, mode, cred, hs).unwrap()
}

/// Fetch 4.8: the preflight request names the method and the unsafe headers.
#[test]
fn the_preflight_request_says_what_will_be_sent() {
    let r = req(
        Mode::Cors,
        Credentials::Omit,
        "PUT",
        API,
        &[
            ("X-B", "1"),
            ("authorization", "t"),
            ("x-a", "1"),
            ("Accept", "*/*"),
        ],
    );
    let p = preflight_request(&r);
    assert_eq!(p.url, API);
    assert_eq!(p.headers.first("origin"), Some("https://app.test"));
    assert_eq!(
        p.headers.first("access-control-request-method"),
        Some("PUT")
    );
    assert_eq!(
        p.headers.first("access-control-request-headers"),
        Some("authorization,x-a,x-b")
    );
    // `Accept: */*` is sent, as Fetch 4.8 has it.
    assert_eq!(p.headers.first("accept"), Some("*/*"));
    let r = req(Mode::Cors, Credentials::Omit, "DELETE", API, &[]);
    assert!(
        !preflight_request(&r)
            .headers
            .contains("access-control-request-headers")
    );
}

fn allow(methods: &str, headers: &str) -> Vec<(&'static str, String)> {
    let mut v = vec![(
        "access-control-allow-origin",
        "https://app.test".to_string(),
    )];
    if !methods.is_empty() {
        v.push(("access-control-allow-methods", methods.into()));
    }
    if !headers.is_empty() {
        v.push(("access-control-allow-headers", headers.into()));
    }
    v
}

fn answer(extra: &[(&str, String)]) -> webnet::Headers {
    let pairs: Vec<(&str, &str)> = extra.iter().map(|(a, b)| (*a, b.as_str())).collect();
    h(&pairs)
}

#[test]
fn the_preflight_answer_must_allow_the_method_and_every_header() {
    let r = req(
        Mode::Cors,
        Credentials::Omit,
        "PUT",
        API,
        &[("x-a", "1"), ("Authorization", "t")],
    );
    let check = |status, methods: &str, headers: &str| {
        check_preflight(&r, status, &answer(&allow(methods, headers)))
    };
    assert!(check(204, "PUT", "x-a, authorization").is_ok());
    assert!(check(200, "GET, put, PUT", "X-A,Authorization").is_ok());
    // Methods are compared as written; the wrong one, none, a failed status.
    assert_eq!(
        check(204, "put", "x-a, authorization"),
        Err(Refusal::Preflight)
    );
    assert_eq!(
        check(204, "POST", "x-a, authorization"),
        Err(Refusal::Preflight)
    );
    assert_eq!(
        check(204, "", "x-a, authorization"),
        Err(Refusal::Preflight)
    );
    assert_eq!(
        check(404, "PUT", "x-a, authorization"),
        Err(Refusal::Preflight)
    );
    assert_eq!(
        check(301, "PUT", "x-a, authorization"),
        Err(Refusal::Preflight)
    );
    assert_eq!(
        check(500, "PUT", "x-a, authorization"),
        Err(Refusal::Preflight)
    );
    assert_eq!(check(204, "PUT", "x-a"), Err(Refusal::Preflight));
    assert_eq!(check(204, "PUT", ""), Err(Refusal::Preflight));
    // `*` covers the rest without credentials, never `Authorization`.
    assert_eq!(check(204, "*", "*"), Err(Refusal::Preflight));
    assert!(check(204, "*", "*, authorization").is_ok());
    assert!(check(204, "*", "authorization, x-a").is_ok());
    let plain = req(Mode::Cors, Credentials::Omit, "PUT", API, &[("x-a", "1")]);
    assert!(check_preflight(&plain, 204, &answer(&allow("*", "*"))).is_ok());
    // With credentials `*` is the name `*`.
    let creds = req(
        Mode::Cors,
        Credentials::Include,
        "PUT",
        API,
        &[("x-a", "1")],
    );
    let mut yes = allow("*", "*");
    yes.push(("access-control-allow-credentials", "true".into()));
    assert_eq!(
        check_preflight(&creds, 204, &answer(&yes)),
        Err(Refusal::Preflight)
    );
    let mut named = allow("PUT", "x-a");
    named.push(("access-control-allow-credentials", "true".into()));
    assert!(check_preflight(&creds, 204, &answer(&named)).is_ok());
    // The CORS check comes first, and a safelisted method needs no listing.
    assert_eq!(
        check_preflight(
            &plain,
            204,
            &h(&[
                ("access-control-allow-methods", "PUT"),
                ("access-control-allow-headers", "x-a")
            ])
        ),
        Err(Refusal::Preflight)
    );
    let get = req(Mode::Cors, Credentials::Omit, "GET", API, &[("x-a", "1")]);
    assert!(check_preflight(&get, 200, &answer(&allow("", "x-a"))).is_ok());
    // A member that is not a name fails the answer.
    assert_eq!(
        check_preflight(&plain, 204, &answer(&allow("PU T", "x-a"))),
        Err(Refusal::Preflight)
    );
}

/// Fetch 4.8, "CORS-preflight cache": an answer lives for its `max-age`.
#[test]
fn a_preflight_answer_is_kept_for_its_max_age() {
    let r = req(Mode::Cors, Credentials::Omit, "PUT", API, &[("x-a", "1")]);
    let mut ans = allow("PUT", "x-a");
    let mut c = PreflightCache::new();
    let permit = |extra: Option<&str>, ans: &mut Vec<(&'static str, String)>| {
        ans.retain(|(n, _)| *n != "access-control-max-age");
        if let Some(v) = extra {
            ans.push(("access-control-max-age", v.into()));
        }
        check_preflight(&r, 204, &answer(ans)).unwrap()
    };
    assert_eq!(permit(None, &mut ans).max_age, DEFAULT_MAX_AGE);
    assert_eq!(permit(Some("600"), &mut ans).max_age, 600);
    assert_eq!(
        permit(Some("99999999999999999999"), &mut ans).max_age,
        MAX_AGE_CAP
    );
    for bad in ["-1", "abc", "1.5", "", "0x10"] {
        assert_eq!(
            permit(Some(bad), &mut ans).max_age,
            DEFAULT_MAX_AGE,
            "{bad:?}"
        );
    }
    let p = permit(Some("100"), &mut ans);
    assert!(!c.allows(&PART, &r, 0));
    c.insert(&PART, &r, p, 1000);
    assert!(c.allows(&PART, &r, 1099));
    assert!(!c.allows(&PART, &r, 1100));
    // Another URL, origin, method, header or credentials mode asks again.
    let other = |m: &str, url: &str, cred, hs: &[(&str, &str)]| {
        c.allows(&PART, &req(Mode::Cors, cred, m, url, hs), 1001)
    };
    assert!(other("PUT", API, Credentials::Omit, &[("x-a", "1")]));
    assert!(!other(
        "PUT",
        "https://api.test/other",
        Credentials::Omit,
        &[("x-a", "1")]
    ));
    assert!(!other("DELETE", API, Credentials::Omit, &[("x-a", "1")]));
    assert!(!other("PUT", API, Credentials::Omit, &[("x-b", "1")]));
    assert!(!other(
        "PUT",
        API,
        Credentials::Omit,
        &[("x-a", "1"), ("authorization", "t")]
    ));
    assert!(!other("PUT", API, Credentials::Include, &[("x-a", "1")]));
    let foreign = Request::new(
        Origin::of("https://evil.test"),
        "PUT",
        API,
        Mode::Cors,
        Credentials::Omit,
        &[("x-a", "1")],
    )
    .unwrap();
    assert!(!c.allows(&PART, &foreign, 1001));
    // A page with an opaque origin, or an answer with no life, keeps nothing.
    let mut c = PreflightCache::new();
    let opaque = Request::new(
        Origin::Opaque,
        "PUT",
        API,
        Mode::Cors,
        Credentials::Omit,
        &[("x-a", "1")],
    )
    .unwrap();
    c.insert(&PART, &opaque, permit(Some("100"), &mut ans), 0);
    c.insert(&PART, &r, permit(Some("0"), &mut ans), 0);
    assert!(c.is_empty());
    // It is bounded.
    for n in 0..preflight::MAX_ANSWERS + 20 {
        let rr = req(
            Mode::Cors,
            Credentials::Omit,
            "PUT",
            &format!("https://api.test/{n}"),
            &[("x-a", "1")],
        );
        c.insert(&PART, &rr, permit(Some("100"), &mut ans), 0);
    }
    assert_eq!(c.len(), preflight::MAX_ANSWERS);
}

/// Fetch 4.8: the answer is kept for one network partition (4.8 "CORS-preflight
/// cache" has the partition key in its key), so a page of another site, or the
/// same origin framed by another, does not use it.
#[test]
fn a_preflight_answer_is_kept_per_partition() {
    let r = req(Mode::Cors, Credentials::Omit, "PUT", API, &[("x-a", "1")]);
    let ok = h(&[
        ("access-control-allow-origin", "https://app.test"),
        ("access-control-allow-methods", "PUT"),
        ("access-control-allow-headers", "x-a"),
        ("access-control-max-age", "600"),
    ]);
    let permit = check_preflight(&r, 204, &ok).unwrap();
    let mut c = PreflightCache::new();
    c.insert(&PART, &r, permit, 0);
    assert!(c.allows(&PART, &r, 1));
    assert!(!c.allows(&OTHER, &r, 1));
    let framed = {
        let top = Origin::of("https://evil.test");
        webnet::origin::Partition::new(&top, &Origin::of("https://app.test")).unwrap()
    };
    assert!(!c.allows(&framed, &r, 1));
}
