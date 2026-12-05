//! Fetch 4.1 and 4.4: a request is judged where a redirect chain has taken it,
//! not where it began; and what a page can ask for to begin with.
mod common;
use common::h;
use webnet::cors::preflight::{check_preflight, needs_preflight, preflight_request};
use webnet::cors::{
    Credentials, Filtered, Hop, MAX_REDIRECTS, Mode, Refusal, Request, Tainting, finish,
    finish_navigation, resolve_location,
};
use webnet::origin::Origin;

const OWN: &str = "https://app.test/r";
const BANK: &str = "https://bank.test/account";

fn page() -> Origin {
    Origin::of("https://app.test")
}

fn new(mode: Mode, cred: Credentials, method: &str, url: &str, hs: &[(&str, &str)]) -> Request {
    Request::new(page(), method, url, mode, cred, hs).unwrap()
}

fn go(r: &mut Request, status: u16, to: &str) -> Result<Hop, Refusal> {
    r.redirect(status, &h(&[("location", to)]))
}

fn allow(origin: &str) -> webnet::Headers {
    h(&[("access-control-allow-origin", origin)])
}

/// HIGH 1: a same-origin request that is sent on to another origin is judged
/// there: the response is not `basic`, and the CORS check applies.
#[test]
fn a_same_origin_request_sent_cross_origin_is_checked_there() {
    let mut r = new(Mode::Cors, Credentials::Omit, "GET", OWN, &[]);
    assert_eq!(r.tainting(), Tainting::Basic);
    assert_eq!(go(&mut r, 302, BANK), Ok(Hop::Followed));
    assert_eq!(r.url(), BANK);
    assert_eq!(r.urls(), [OWN, BANK]);
    assert_eq!(r.tainting(), Tainting::Cors);
    let secret = b"balance".to_vec();
    assert_eq!(
        finish(&r, 200, h(&[]), secret.clone()),
        Err(Refusal::CorsCheck)
    );
    assert_eq!(
        finish(&r, 200, allow("https://other.test"), secret.clone()),
        Err(Refusal::CorsCheck)
    );
    let out = finish(&r, 200, allow("https://app.test"), secret).unwrap();
    assert!(matches!(out, Filtered::Cors(_)));
}

/// 4.1: once `cors`, always `cors`: a hop back to the page's own origin does
/// not make the response `basic`.
#[test]
fn tainting_does_not_go_back() {
    let mut r = new(Mode::Cors, Credentials::Omit, "GET", OWN, &[]);
    go(&mut r, 302, BANK).unwrap();
    assert_eq!(
        r.redirect(
            302,
            &h(&[
                ("access-control-allow-origin", "*"),
                ("location", "https://app.test/home")
            ])
        ),
        Ok(Hop::Followed)
    );
    assert_eq!(r.tainting(), Tainting::Cors);
    assert_eq!(
        finish(&r, 200, h(&[]), b"x".to_vec()),
        Err(Refusal::CorsCheck)
    );
}

/// 4.1: mode `same-origin` is an error at the hop that leaves the origin.
#[test]
fn same_origin_mode_stops_at_the_hop_out() {
    let mut r = new(Mode::SameOrigin, Credentials::Omit, "GET", OWN, &[]);
    assert_eq!(go(&mut r, 302, "https://app.test/b"), Ok(Hop::Followed));
    assert_eq!(go(&mut r, 302, BANK), Err(Refusal::SameOriginOnly));
}

/// 4.1: a `no-cors` request redirected out is opaque, and CORP is judged by the
/// URL it ended at.
#[test]
fn a_no_cors_request_sent_cross_origin_is_opaque_and_judged_by_its_end() {
    let mut r = new(Mode::NoCors, Credentials::Omit, "GET", OWN, &[]);
    assert_eq!(r.tainting(), Tainting::Basic);
    go(&mut r, 302, BANK).unwrap();
    assert_eq!(r.tainting(), Tainting::Opaque);
    assert_eq!(finish(&r, 200, h(&[]), b"x".to_vec()), Ok(Filtered::Opaque));
    let policy = h(&[("cross-origin-resource-policy", "same-origin")]);
    assert_eq!(
        finish(&r, 200, policy, b"x".to_vec()),
        Err(Refusal::ResourcePolicy)
    );
}

/// 4.4 step 15 and 3.2: after the request goes through another origin its
/// origin is `null`: the check wants `null`, and `Origin` says it.
#[test]
fn a_tainted_origin_is_checked_and_sent_as_null() {
    let mut r = new(
        Mode::Cors,
        Credentials::Omit,
        "GET",
        "https://api.test/x",
        &[],
    );
    assert!(!r.tainted_origin());
    assert_eq!(r.origin_header().as_deref(), Some("https://app.test"));
    let hop = |to: &str| {
        h(&[
            ("access-control-allow-origin", "https://app.test"),
            ("location", to),
        ])
    };
    assert_eq!(
        r.redirect(302, &hop("https://third.test/y")),
        Ok(Hop::Followed)
    );
    assert!(r.tainted_origin());
    assert_eq!(r.origin_header().as_deref(), Some("null"));
    let page_name = finish(&r, 200, allow("https://app.test"), b"x".to_vec());
    assert_eq!(page_name, Err(Refusal::CorsCheck));
    assert!(matches!(
        finish(&r, 200, allow("null"), b"x".to_vec()),
        Ok(Filtered::Cors(_))
    ));
    assert!(matches!(
        finish(&r, 200, allow("*"), b"x".to_vec()),
        Ok(Filtered::Cors(_))
    ));
    // With credentials `*` is no answer, and `null` needs the credentials line.
    let mut c = new(
        Mode::Cors,
        Credentials::Include,
        "GET",
        "https://api.test/x",
        &[],
    );
    let hop = h(&[
        ("access-control-allow-origin", "https://app.test"),
        ("access-control-allow-credentials", "true"),
        ("location", "https://third.test/y"),
    ]);
    c.redirect(302, &hop).unwrap();
    let null_only = h(&[("access-control-allow-origin", "null")]);
    assert_eq!(finish(&c, 200, null_only, vec![]), Err(Refusal::CorsCheck));
    let ok = h(&[
        ("access-control-allow-origin", "null"),
        ("access-control-allow-credentials", "true"),
    ]);
    assert!(finish(&c, 200, ok, vec![]).is_ok());
    // The preflight of a tainted request says `null` too.
    let mut p = new(
        Mode::Cors,
        Credentials::Omit,
        "PUT",
        "https://api.test/x",
        &[],
    );
    let go_on = h(&[
        ("access-control-allow-origin", "https://app.test"),
        ("location", "https://third.test/y"),
    ]);
    p.redirect(307, &go_on).unwrap();
    assert!(needs_preflight(&p));
    assert_eq!(preflight_request(&p).headers.first("origin"), Some("null"));
}

/// HTTP fetch: a `cors` response is checked whether or not it redirects.
#[test]
fn the_redirect_response_itself_is_checked() {
    let mut r = new(
        Mode::Cors,
        Credentials::Omit,
        "GET",
        "https://api.test/x",
        &[],
    );
    let hops = h(&[("location", "https://api.test/y")]);
    assert_eq!(r.redirect(302, &hops), Err(Refusal::CorsCheck));
    // A same-origin one is not (it is `basic`).
    let mut own = new(Mode::Cors, Credentials::Omit, "GET", OWN, &[]);
    assert_eq!(own.redirect(302, &hops), Ok(Hop::Followed));
}

/// 4.4 steps 8 and 9: a user name or password in the target.
#[test]
fn a_redirect_may_not_carry_credentials_across_origins() {
    for to in [
        "https://u:p@third.test/x",
        "https://u@third.test/x",
        "https://@third.test/x",
        "//u:p@third.test/",
    ] {
        let mut r = new(
            Mode::Cors,
            Credentials::Omit,
            "GET",
            "https://api.test/x",
            &[],
        );
        let hop = h(&[("access-control-allow-origin", "*"), ("location", to)]);
        assert_eq!(
            r.redirect(302, &hop),
            Err(Refusal::RedirectCredentials),
            "{to}"
        );
    }
    // Step 9: whatever the target's origin, a request tainted `cors` takes none.
    let mut r = new(
        Mode::Cors,
        Credentials::Omit,
        "GET",
        "https://api.test/x",
        &[],
    );
    let hop = h(&[
        ("access-control-allow-origin", "*"),
        ("location", "https://u:p@api.test/y"),
    ]);
    assert_eq!(r.redirect(302, &hop), Err(Refusal::RedirectCredentials));
    // A same-origin request that stays `basic` may follow one on its own origin.
    let mut own = new(Mode::SameOrigin, Credentials::Omit, "GET", OWN, &[]);
    assert_eq!(
        go(&mut own, 302, "https://u:p@app.test/y"),
        Ok(Hop::Followed)
    );
}

/// MEDIUM 7: a `Location` is read by a rule, not repaired; the forms that some
/// readers take as another origin are refused.
#[test]
fn a_location_is_a_plain_reference_or_nothing() {
    let base = "https://app.test/a/b?q=1#f";
    let ok = |loc: &str| resolve_location(base, loc);
    assert_eq!(ok("https://x.test/p"), Ok("https://x.test/p".into()));
    assert_eq!(ok("HTTPS://x.test/p"), Ok("HTTPS://x.test/p".into()));
    assert_eq!(ok("//x.test/p"), Ok("https://x.test/p".into()));
    assert_eq!(ok("/p?z"), Ok("https://app.test/p?z".into()));
    assert_eq!(ok("c"), Ok("https://app.test/a/c".into()));
    assert_eq!(ok("../c"), Ok("https://app.test/a/../c".into()));
    assert_eq!(ok("?z"), Ok("https://app.test/a/b?z".into()));
    assert_eq!(ok("#g"), Ok("https://app.test/a/b?q=1".into()));
    assert_eq!(
        resolve_location("https://app.test", "c"),
        Ok("https://app.test/c".into())
    );
    assert_eq!(
        resolve_location("https://app.test:8443/x", "/y"),
        Ok("https://app.test:8443/y".into())
    );
    for bad in [
        "",
        "/\\third.test",
        "\\\\third.test",
        "\\/third.test",
        "http:third.test",
        "https:third.test",
        "http:/third.test",
        "http:\\\\third.test",
        " //third.test",
        "\t//third.test",
        "//third.test ",
        "//third.test\n",
        "/\t/third.test",
        "ht\ttps://third.test",
        "javascript:alert(1)",
        "data:text/html,x",
        "file:///etc/passwd",
        "ftp://third.test/",
        "mailto:a@b",
        "a:b",
        "\u{7f}",
        "x\0y",
    ] {
        assert_eq!(ok(bad), Err(Refusal::Url), "{bad:?}");
    }
    // And through a chain: each ends at the origin it names, or not at all.
    for (to, tainted) in [
        ("//third.test/x", true),
        ("/x", false),
        ("x", false),
        ("https://third.test/x", true),
    ] {
        let mut r = new(
            Mode::Cors,
            Credentials::Omit,
            "GET",
            "https://api.test/a",
            &[],
        );
        let hop = h(&[
            ("access-control-allow-origin", "https://app.test"),
            ("location", to),
        ]);
        assert_eq!(r.redirect(302, &hop), Ok(Hop::Followed), "{to}");
        assert_eq!(r.tainted_origin(), tainted, "{to}");
    }
    for to in ["/\\third.test", "http:third.test", "\\\\third.test"] {
        let mut r = new(
            Mode::Cors,
            Credentials::Omit,
            "GET",
            "https://api.test/a",
            &[],
        );
        let hop = h(&[
            ("access-control-allow-origin", "https://app.test"),
            ("location", to),
        ]);
        assert_eq!(r.redirect(302, &hop), Err(Refusal::Url), "{to}");
    }
    // Two `Location` lines are not one.
    let mut r = new(Mode::Cors, Credentials::Omit, "GET", OWN, &[]);
    let two = h(&[("location", "/a"), ("location", "/b")]);
    assert_eq!(r.redirect(302, &two), Err(Refusal::Url));
}

/// MEDIUM 8, 4.4 step 14: `Authorization` does not follow a redirect to another origin.
#[test]
fn authorization_does_not_cross_origins_on_a_redirect() {
    let hs = [("authorization", "Bearer t"), ("x-a", "1")];
    let mut r = new(
        Mode::Cors,
        Credentials::Omit,
        "GET",
        "https://api.test/x",
        &hs,
    );
    let ok = |to: &str| {
        h(&[
            ("access-control-allow-origin", "https://app.test"),
            ("location", to),
        ])
    };
    r.redirect(302, &ok("https://api.test/y")).unwrap();
    assert!(r.headers().contains("authorization"));
    r.redirect(302, &ok("https://api.test:8443/y")).unwrap();
    assert!(!r.headers().contains("authorization"));
    assert!(r.headers().contains("x-a"));
    // Even to the page's own origin and back it does not return.
    let mut r = new(
        Mode::Cors,
        Credentials::Omit,
        "GET",
        "https://api.test/x",
        &hs,
    );
    r.redirect(302, &ok("https://app.test/y")).unwrap();
    assert!(!r.headers().contains("authorization"));
}

/// 4.4: a 301 or 302 to a `POST`, and a 303, become a `GET` without the body's
/// headers; a 307 and 308 keep the method. At most 20 hops.
#[test]
fn the_method_and_the_hop_count_follow_the_status() {
    let hs = [("content-type", "text/plain"), ("x-a", "1")];
    for (status, method, becomes) in [
        (301, "POST", "GET"),
        (302, "POST", "GET"),
        (303, "POST", "GET"),
        (303, "PUT", "GET"),
        (303, "GET", "GET"),
        (301, "PUT", "PUT"),
        (307, "POST", "POST"),
        (308, "PUT", "PUT"),
    ] {
        let mut r = new(Mode::Cors, Credentials::Omit, method, OWN, &hs);
        go(&mut r, status, "/n").unwrap();
        assert_eq!(r.method(), becomes, "{status} {method}");
        assert_eq!(
            r.headers().contains("content-type"),
            becomes == method,
            "{status} {method}"
        );
        assert!(r.headers().contains("x-a"));
    }
    let mut r = new(Mode::Cors, Credentials::Omit, "GET", OWN, &[]);
    for _ in 0..MAX_REDIRECTS {
        assert_eq!(go(&mut r, 302, "/n"), Ok(Hop::Followed));
    }
    assert_eq!(go(&mut r, 302, "/n"), Err(Refusal::TooManyRedirects));
    // Not a redirect: a status, or no `Location`.
    let mut r = new(Mode::Cors, Credentials::Omit, "GET", OWN, &[]);
    assert_eq!(go(&mut r, 200, "/n"), Ok(Hop::Final));
    assert_eq!(go(&mut r, 304, "/n"), Ok(Hop::Final));
    assert_eq!(r.redirect(302, &h(&[])), Ok(Hop::Final));
    assert_eq!(r.urls().len(), 1);
}

/// HIGH 2, Fetch 5.4: a page cannot ask for a navigation, which is always `basic`.
#[test]
fn a_page_cannot_make_a_navigation_and_a_navigation_is_not_a_page_response() {
    let page_nav = Request::new(page(), "GET", BANK, Mode::Navigate, Credentials::Omit, &[]);
    assert_eq!(page_nav.unwrap_err(), Refusal::Navigation);
    let nav = Request::navigation("GET", BANK).unwrap();
    assert_eq!(nav.mode(), Mode::Navigate);
    assert_eq!(nav.tainting(), Tainting::Basic);
    assert_eq!(
        finish(&nav, 200, h(&[("x", "1")]), b"secret".to_vec()),
        Err(Refusal::Navigation)
    );
    let shown = finish_navigation(&nav, 200, h(&[("x", "1")]), b"page".to_vec()).unwrap();
    assert_eq!((shown.status, shown.body.as_slice()), (200, &b"page"[..]));
    // And a page's request does not become one.
    let own = new(Mode::Cors, Credentials::Omit, "GET", OWN, &[]);
    assert_eq!(
        finish_navigation(&own, 200, h(&[]), vec![]).unwrap_err(),
        Refusal::Navigation
    );
    assert!(Request::navigation("TRACE", BANK).is_err());
    assert!(Request::navigation("GET", "file:///x").is_err());
    assert_eq!(
        Request::navigation("GET", "https://u:p@bank.test/").unwrap_err(),
        Refusal::UrlCredentials
    );
}

/// HIGH 3, Fetch 5.4: a `no-cors` request keeps only the four no-CORS-safelisted
/// names with safelisted values, so it can be sent without asking.
#[test]
fn a_no_cors_request_carries_only_no_cors_safelisted_headers() {
    let r = Request::new(
        page(),
        "POST",
        BANK,
        Mode::NoCors,
        Credentials::Include,
        &[
            ("X-Other", "1"),
            ("X-CSRF-Token", "t"),
            ("Authorization", "Bearer t"),
            ("Accept", "*/*"),
            ("Accept-Language", "en"),
            ("Content-Language", "en"),
            ("Range", "bytes=0-9"),
            ("Content-Type", "text/plain;charset=UTF-8"),
        ],
    )
    .unwrap();
    let names: Vec<_> = r.headers().iter().collect();
    assert_eq!(
        names,
        [
            ("accept", "*/*"),
            ("accept-language", "en"),
            ("content-language", "en"),
            ("content-type", "text/plain;charset=UTF-8"),
        ]
    );
    assert!(!needs_preflight(&r));
    // Under `cors` the same lines are kept (and ask first).
    let c = Request::new(
        page(),
        "POST",
        BANK,
        Mode::Cors,
        Credentials::Omit,
        &[("X-CSRF-Token", "t")],
    )
    .unwrap();
    assert!(c.headers().contains("x-csrf-token") && needs_preflight(&c));
}

/// MEDIUM 10, Fetch 5.4: a URL with a user name or password is refused.
#[test]
fn a_url_with_credentials_is_refused() {
    for u in [
        "https://u:p@api.test/x",
        "https://u@api.test/",
        "https://:p@api.test/",
        "https://@api.test/",
    ] {
        let r = Request::new(page(), "GET", u, Mode::Cors, Credentials::Omit, &[]);
        assert_eq!(r.unwrap_err(), Refusal::UrlCredentials, "{u}");
    }
}

/// A secure page's request is not sent on to plain `http` by a redirect.
#[test]
fn a_secure_page_is_not_redirected_to_plain_http() {
    let mut r = new(Mode::Cors, Credentials::Omit, "GET", OWN, &[]);
    assert_eq!(
        go(&mut r, 302, "http://app.test/x"),
        Err(Refusal::Downgrade)
    );
    assert_eq!(go(&mut r, 302, "//app.test/x"), Ok(Hop::Followed));
    let ok = h(&[
        ("access-control-allow-origin", "*"),
        ("location", "http://third.test/"),
    ]);
    let mut c = new(
        Mode::Cors,
        Credentials::Omit,
        "GET",
        "https://api.test/x",
        &[],
    );
    assert_eq!(c.redirect(302, &ok), Err(Refusal::Downgrade));
    // A plain page may go to plain.
    let mut plain = Request::new(
        Origin::of("http://old.test"),
        "GET",
        "http://old.test/a",
        Mode::Cors,
        Credentials::Omit,
        &[],
    )
    .unwrap();
    assert_eq!(go(&mut plain, 302, "http://old.test/b"), Ok(Hop::Followed));
}

/// `Navigated` has no conversion to `Filtered`: if one is added, the two impls
/// below overlap and this does not compile.
#[test]
fn a_navigation_response_cannot_become_a_page_response() {
    trait AmbiguousIfInto<A> {
        fn check() {}
    }
    impl<T> AmbiguousIfInto<()> for T {}
    struct Converts;
    impl<T: Into<Filtered>> AmbiguousIfInto<Converts> for T {}
    <webnet::cors::Navigated as AmbiguousIfInto<_>>::check();
}

/// No partition for an opaque origin: so no cache request can be made for one.
#[test]
fn nothing_is_cached_for_an_opaque_origin() {
    let o = Origin::of("https://app.test");
    assert!(webnet::origin::Partition::new(&Origin::Opaque, &o).is_none());
    assert!(webnet::origin::Partition::new(&o, &Origin::of("data:text/plain,x")).is_none());
    assert!(webnet::origin::Partition::new(&o, &o).is_some());
}

/// MEDIUM A, Fetch 4.8: the preflight of a tainted request is sent with
/// `Origin: null`, so it is checked against `null`: a server that answers a
/// static `https://app.test` does not allow the write.
#[test]
fn a_tainted_requests_preflight_is_checked_against_null() {
    let creds = |extra: &[(&str, &str)]| {
        let mut v = vec![
            ("access-control-allow-origin", "https://app.test"),
            ("access-control-allow-credentials", "true"),
        ];
        v.extend_from_slice(extra);
        h(&v)
    };
    let mut r = new(
        Mode::Cors,
        Credentials::Include,
        "PUT",
        "https://api.test/x",
        &[],
    );
    r.redirect(307, &creds(&[("location", "https://third.test/y")]))
        .unwrap();
    assert!(r.tainted_origin() && r.method() == "PUT");
    let answer = |origin: &str, creds: bool| {
        let mut v = vec![
            ("access-control-allow-origin", origin),
            ("access-control-allow-methods", "PUT"),
        ];
        if creds {
            v.push(("access-control-allow-credentials", "true"));
        }
        h(&v)
    };
    // A static app.test (the page's own name): refused.
    assert_eq!(
        check_preflight(&r, 204, &answer("https://app.test", true)),
        Err(Refusal::Preflight)
    );
    // `*` with credentials: refused. `null`: allowed, with the credentials line.
    assert_eq!(
        check_preflight(&r, 204, &answer("*", true)),
        Err(Refusal::Preflight)
    );
    assert_eq!(
        check_preflight(&r, 204, &answer("null", false)),
        Err(Refusal::Preflight)
    );
    assert!(check_preflight(&r, 204, &answer("null", true)).is_ok());
    // Not tainted: the page's own name is the answer.
    let own = new(
        Mode::Cors,
        Credentials::Include,
        "PUT",
        "https://api.test/x",
        &[],
    );
    assert!(check_preflight(&own, 204, &answer("https://app.test", true)).is_ok());
    assert_eq!(
        check_preflight(&own, 204, &answer("null", true)),
        Err(Refusal::Preflight)
    );
}

/// Fetch 4.4: the flag is never cleared: a chain that goes out, through a third
/// origin and home again is still tainted.
#[test]
fn a_chain_back_to_the_page_stays_tainted() {
    let mut r = new(
        Mode::Cors,
        Credentials::Omit,
        "GET",
        "https://api.test/x",
        &[],
    );
    let hop = |to: &str| h(&[("access-control-allow-origin", "*"), ("location", to)]);
    r.redirect(302, &hop("https://third.test/y")).unwrap();
    assert!(r.tainted_origin());
    r.redirect(302, &hop("https://app.test/home")).unwrap();
    assert!(r.tainted_origin());
    assert_eq!(r.origin_header().as_deref(), Some("null"));
    assert_eq!(r.tainting(), Tainting::Cors);
    r.redirect(302, &hop("https://api.test/z")).unwrap();
    assert!(r.tainted_origin());
}

/// Fetch 3.2: `Origin` goes with `cors` and with any method but `GET` and `HEAD`.
#[test]
fn the_origin_header_goes_with_cors_and_with_unsafe_methods() {
    let o = |mode, m: &str, url: &str| new(mode, Credentials::Omit, m, url, &[]).origin_header();
    assert_eq!(
        o(Mode::Cors, "GET", BANK).as_deref(),
        Some("https://app.test")
    );
    assert_eq!(o(Mode::NoCors, "GET", BANK), None);
    assert_eq!(o(Mode::NoCors, "HEAD", BANK), None);
    assert_eq!(
        o(Mode::NoCors, "POST", BANK).as_deref(),
        Some("https://app.test")
    );
    assert_eq!(o(Mode::Cors, "GET", OWN), None);
    assert_eq!(
        o(Mode::Cors, "POST", OWN).as_deref(),
        Some("https://app.test")
    );
    assert_eq!(
        o(Mode::SameOrigin, "POST", OWN).as_deref(),
        Some("https://app.test")
    );
    assert_eq!(o(Mode::SameOrigin, "GET", OWN), None);
    let nav = Request::navigation("GET", BANK).unwrap();
    assert_eq!(nav.origin_header(), None);
}

/// LOW C: a hop that is refused leaves the request where it was, so a caller that
/// ignores the error does not go on to read a cross-origin answer as `basic`.
#[test]
fn a_refused_hop_changes_nothing() {
    let mut r = new(
        Mode::SameOrigin,
        Credentials::Omit,
        "POST",
        OWN,
        &[("content-type", "text/plain"), ("authorization", "t")],
    );
    assert_eq!(go(&mut r, 302, BANK), Err(Refusal::SameOriginOnly));
    assert_eq!(r.urls(), [OWN]);
    assert_eq!(r.method(), "POST");
    assert!(r.headers().contains("content-type") && r.headers().contains("authorization"));
    assert_eq!(r.tainting(), Tainting::Basic);
    assert!(!r.tainted_origin());
    // Nothing was spent of the 20 either.
    for _ in 0..MAX_REDIRECTS {
        let _ = go(&mut r, 302, BANK);
    }
    assert_eq!(go(&mut r, 302, "/n"), Ok(Hop::Followed));
    // A refused downgrade, or credentials, likewise.
    let mut c = new(
        Mode::Cors,
        Credentials::Omit,
        "GET",
        OWN,
        &[("authorization", "t")],
    );
    assert_eq!(
        go(&mut c, 302, "http://other.test/"),
        Err(Refusal::Downgrade)
    );
    assert_eq!(c.urls().len(), 1);
    assert!(c.headers().contains("authorization"));
}

/// LOW D, Fetch HTTP fetch: an opaque request's redirect responses are held to
/// the resource policy too.
#[test]
fn an_opaque_hop_is_held_to_the_resource_policy() {
    let mut r = new(Mode::NoCors, Credentials::Omit, "GET", OWN, &[]);
    go(&mut r, 302, BANK).unwrap();
    assert_eq!(r.tainting(), Tainting::Opaque);
    let blocked = h(&[
        ("cross-origin-resource-policy", "same-origin"),
        ("location", "https://third.test/"),
    ]);
    assert_eq!(r.redirect(302, &blocked), Err(Refusal::ResourcePolicy));
    assert_eq!(r.url(), BANK);
    let open = h(&[
        ("cross-origin-resource-policy", "cross-origin"),
        ("location", "https://third.test/"),
    ]);
    assert_eq!(r.redirect(302, &open), Ok(Hop::Followed));
}

/// LOW G: a name's lines are judged as the one value they make together.
#[test]
fn the_no_cors_guard_judges_the_combined_value() {
    let long = "e".repeat(70);
    let lines = [("Accept", long.as_str()), ("Accept", long.as_str())];
    let r = Request::new(page(), "GET", BANK, Mode::NoCors, Credentials::Omit, &lines).unwrap();
    // Each is short; together they are over 128 bytes: not safelisted.
    assert!(!r.headers().contains("accept"));
    let ok = [("Accept", "text/html"), ("accept", "*/*")];
    let r = Request::new(page(), "GET", BANK, Mode::NoCors, Credentials::Omit, &ok).unwrap();
    assert_eq!(r.headers().first("accept"), Some("text/html, */*"));
    assert_eq!(r.headers().get_all("accept").count(), 1);
    // One unsafe line spoils the combination.
    let bad = [("Accept", "text/html"), ("accept", "a{b}")];
    let r = Request::new(page(), "GET", BANK, Mode::NoCors, Credentials::Omit, &bad).unwrap();
    assert!(!r.headers().contains("accept"));
    // Two `Content-Type` lines are a list, not a form type.
    let two = [
        ("content-type", "text/plain"),
        ("content-type", "application/json"),
    ];
    let r = Request::new(page(), "POST", BANK, Mode::NoCors, Credentials::Omit, &two).unwrap();
    assert!(!r.headers().contains("content-type"));
}

/// LOW I: a downgrade is refused for a page the caller says is secure whatever its
/// origin; a plain page may go to plain.
#[test]
fn a_secure_context_is_not_taken_to_plain_http() {
    let sandboxed = Request::new(
        Origin::Opaque,
        "GET",
        "https://api.test/x",
        Mode::Cors,
        Credentials::Omit,
        &[],
    )
    .unwrap();
    let mut open = sandboxed.clone();
    let hop = h(&[
        ("access-control-allow-origin", "*"),
        ("location", "http://api.test/x"),
    ]);
    assert_eq!(open.redirect(302, &hop), Ok(Hop::Followed));
    let mut secure = sandboxed.with_secure_context(true);
    assert_eq!(secure.redirect(302, &hop), Err(Refusal::Downgrade));
    assert_eq!(secure.url(), "https://api.test/x");
    // An https page that says it is not one (a caller's own call) may.
    let mut loose = new(Mode::Cors, Credentials::Omit, "GET", OWN, &[]).with_secure_context(false);
    assert_eq!(go(&mut loose, 302, "http://app.test/x"), Ok(Hop::Followed));
}
