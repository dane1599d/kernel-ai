//! The Fetch standard's CORS preflight and its cache, the `Origin` header and redirects.
mod common;
use common::h;
use webnet::cors::preflight::{
    self, DEFAULT_MAX_AGE, MAX_AGE_CAP, PreflightCache, check_preflight, preflight_request,
};
use webnet::cors::{Credentials, Mode, Refusal, Request, follow_redirect};
use webnet::origin::Origin;

const PAGE: &str = "https://app.test";
const API: &str = "https://api.test/data";

fn page() -> Origin {
    Origin::of(PAGE)
}

fn req(mode: Mode, cred: Credentials, method: &str, url: &str, hs: &[(&str, &str)]) -> Request {
    Request::new(page(), method, url, mode, cred, hs).unwrap()
}

fn cors(hs: &[(&str, &str)]) -> Request {
    req(Mode::Cors, Credentials::SameOrigin, "GET", API, hs)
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
    let p = preflight_request(&r, false);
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
    assert_eq!(
        preflight_request(&r, true).headers.first("origin"),
        Some("null")
    );
    let r = req(Mode::Cors, Credentials::Omit, "DELETE", API, &[]);
    assert!(
        !preflight_request(&r, false)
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
    assert!(!c.allows(&r, 0));
    c.insert(&r, p, 1000);
    assert!(c.allows(&r, 1099));
    assert!(!c.allows(&r, 1100));
    // Another URL, origin, method, header or credentials mode asks again.
    let other = |m: &str, url: &str, cred, hs: &[(&str, &str)]| {
        c.allows(&req(Mode::Cors, cred, m, url, hs), 1001)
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
    assert!(!c.allows(&foreign, 1001));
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
    c.insert(&opaque, permit(Some("100"), &mut ans), 0);
    c.insert(&r, permit(Some("0"), &mut ans), 0);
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
        c.insert(&rr, permit(Some("100"), &mut ans), 0);
    }
    assert_eq!(c.len(), preflight::MAX_ANSWERS);
}

/// Fetch 3.2, `Origin` request header.
#[test]
fn the_origin_header_goes_with_cors_and_with_unsafe_methods() {
    let o = |mode, m: &str, url: &str, tainted| {
        req(mode, Credentials::Omit, m, url, &[]).origin_header(tainted)
    };
    assert_eq!(
        o(Mode::Cors, "GET", API, false).as_deref(),
        Some("https://app.test")
    );
    assert_eq!(o(Mode::Cors, "GET", API, true).as_deref(), Some("null"));
    assert_eq!(o(Mode::NoCors, "GET", API, false), None);
    assert_eq!(o(Mode::NoCors, "HEAD", API, false), None);
    assert_eq!(
        o(Mode::NoCors, "POST", API, false).as_deref(),
        Some("https://app.test")
    );
    assert_eq!(o(Mode::Cors, "GET", "https://app.test/x", false), None);
    assert_eq!(
        o(Mode::Cors, "POST", "https://app.test/x", false).as_deref(),
        Some("https://app.test")
    );
}

/// Fetch 4.4, the redirect steps that bear on origins.
#[test]
fn a_redirect_may_not_carry_credentials_across_origins_and_taints_the_origin() {
    let r = cors(&[]);
    let go = |from: &str, to: &str, tainted| follow_redirect(&r, from, to, tainted);
    assert_eq!(go(API, "https://api.test/next", false), Ok(false));
    assert_eq!(go(API, "/next", false), Ok(false));
    assert_eq!(go(API, "next?x=1", false), Ok(false));
    // From the server's origin to a third, after leaving the page's own: tainted.
    assert_eq!(go(API, "https://third.test/x", false), Ok(true));
    assert_eq!(go(API, "//third.test/x", false), Ok(true));
    assert_eq!(go(API, "https://api.test:8443/x", false), Ok(true));
    assert_eq!(
        go("https://third.test/x", "https://third.test/y", true),
        Ok(true)
    );
    // The step looks at the URL it leaves and the one it goes to, so a return to
    // the page's own origin from another still taints (Fetch 4.4).
    assert_eq!(go(API, "https://app.test/x", false), Ok(true));
    // A cross-origin target with a user name or a password is an error.
    for to in [
        "https://u:p@third.test/x",
        "https://u@third.test/x",
        "https://@third.test/x",
        "//u:p@third.test/",
    ] {
        assert_eq!(
            go(API, to, false),
            Err(Refusal::RedirectCredentials),
            "{to}"
        );
    }
    // To a scheme that is not http(s), or not a URL.
    for to in [
        "file:///etc/passwd",
        "ftp://a.test/",
        "https://",
        "https://a b.test/",
        "javascript://x/%0aalert(1)",
    ] {
        assert!(go(API, to, false).is_err(), "{to}");
    }
    // A same-origin request is not the CORS case: a page's own redirect.
    let own = req(
        Mode::Cors,
        Credentials::Omit,
        "GET",
        "https://app.test/a",
        &[],
    );
    assert_eq!(
        follow_redirect(&own, "https://app.test/a", "https://app.test/b", false),
        Ok(false)
    );
    let origin = own.origin_header(false);
    assert_eq!(origin, None);
}
