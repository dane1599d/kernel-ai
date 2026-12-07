//! The Fetch standard's origin, tainting, CORS check, preflight and filtering.
mod common;
use common::h;
use webnet::cors::preflight::{needs_preflight, unsafe_header_names};
use webnet::cors::{
    Credentials, Filtered, Mode, Refusal, Request, Tainting, cors_check, finish,
    is_forbidden_request_header, resource_policy_check,
};
use webnet::origin::{Origin, parse_url, same_origin};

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

#[test]
fn origins_are_scheme_host_and_port() {
    let o = |u: &str| Origin::of(u);
    assert!(same_origin(
        &o("https://a.test/x?y#z"),
        &o("https://A.TEST:443/")
    ));
    assert!(same_origin(&o("http://a.test"), &o("http://a.test:80/p")));
    assert!(!same_origin(&o("http://a.test"), &o("https://a.test")));
    assert!(!same_origin(
        &o("https://a.test"),
        &o("https://a.test:8443")
    ));
    assert!(!same_origin(&o("https://a.test"), &o("https://b.a.test")));
    assert!(!same_origin(
        &o("https://a.test"),
        &o("https://a.test.evil")
    ));
    // An opaque origin is the same as nothing, itself included.
    assert_eq!(o("data:text/plain,hi"), Origin::Opaque);
    assert!(!same_origin(&Origin::Opaque, &Origin::Opaque));
    assert_eq!(Origin::Opaque.serialize(), "null");
    assert_eq!(o("https://a.test:443/x").serialize(), "https://a.test");
    assert_eq!(o("http://a.test:8080/x").serialize(), "http://a.test:8080");
    assert_eq!(o("http://[::1]:80/").serialize(), "http://[::1]");
    // One string is one origin: nothing is repaired.
    for bad in [
        "https://a.test\\@evil.test/",
        "https://a.test /x",
        "https://a.test:99999/",
        "https://a.test:80a/",
        "https:/a.test",
        "https://",
        "https://%61.test/",
        "http:a.test",
        "https://a.test\n.evil/",
        "https://[::1/",
        "https://\u{e9}.test/",
        "1http://a.test/",
    ] {
        assert!(parse_url(bad).is_none(), "{bad:?}");
    }
    // The last `@` ends the user information: the host is what follows it.
    let p = parse_url("https://a.test@evil.test/x").unwrap();
    assert_eq!((p.host.as_str(), p.has_credentials), ("evil.test", true));
}

/// Fetch 4.1: a response's tainting follows the mode and the origin.
#[test]
fn tainting_follows_mode_and_origin() {
    let t = |mode, url| req_try(mode, "GET", url).map(|r| r.tainting());
    assert_eq!(t(Mode::Cors, "https://app.test/x"), Ok(Tainting::Basic));
    assert_eq!(
        t(Mode::SameOrigin, "https://app.test/x"),
        Ok(Tainting::Basic)
    );
    assert_eq!(t(Mode::SameOrigin, API), Err(Refusal::SameOriginOnly));
    assert_eq!(t(Mode::NoCors, API), Ok(Tainting::Opaque));
    assert_eq!(t(Mode::Cors, API), Ok(Tainting::Cors));
    // Another port, scheme or host is another origin.
    assert_eq!(t(Mode::NoCors, "http://app.test/x"), Ok(Tainting::Opaque));
    assert_eq!(
        t(Mode::NoCors, "https://app.test:8443/x"),
        Ok(Tainting::Opaque)
    );
}

fn req_try(mode: Mode, method: &str, url: &str) -> Result<Request, Refusal> {
    Request::new(page(), method, url, mode, Credentials::Omit, &[])
}

/// Fetch 2.2.1, 2.2.2, 5.4: what a page may not send.
#[test]
fn a_page_cannot_make_a_forbidden_request() {
    let mk = |m: &str, u: &str, mode, hs: &[(&str, &str)]| {
        Request::new(page(), m, u, mode, Credentials::Omit, hs).map(|_| ())
    };
    for m in [
        "CONNECT", "connect", "TRACE", "TrAcK", "", "GE T", "GET\r\n",
    ] {
        assert_eq!(mk(m, API, Mode::Cors, &[]), Err(Refusal::Method), "{m:?}");
    }
    assert_eq!(
        mk("PUT", API, Mode::NoCors, &[]),
        Err(Refusal::NoCorsMethod)
    );
    assert!(mk("post", API, Mode::NoCors, &[]).is_ok());
    for u in [
        "file:///etc/passwd",
        "data:text/plain,x",
        "ftp://a.test/",
        "javascript:alert(1)",
        "//a.test/",
        "/x",
        "",
    ] {
        assert_eq!(mk("GET", u, Mode::Cors, &[]), Err(Refusal::Url), "{u:?}");
    }
    for (n, v) in [
        ("Host", "evil.test"),
        ("cookie", "a=b"),
        ("Origin", "https://evil.test"),
        ("Referer", "x"),
        ("Content-Length", "0"),
        ("Transfer-Encoding", "chunked"),
        ("Sec-Fetch-Mode", "x"),
        ("sec-anything", "x"),
        ("Proxy-Authorization", "x"),
        ("Access-Control-Request-Method", "PUT"),
        ("X-HTTP-Method-Override", "TRACE"),
        ("X-Method-Override", "get, CONNECT"),
    ] {
        assert_eq!(
            mk("GET", API, Mode::Cors, &[(n, v)]),
            Err(Refusal::ForbiddenHeader),
            "{n}"
        );
        assert!(is_forbidden_request_header(n, v));
    }
    assert!(mk("GET", API, Mode::Cors, &[("X-HTTP-Method-Override", "PUT")]).is_ok());
    assert_eq!(
        mk("GET", API, Mode::Cors, &[("bad name", "x")]),
        Err(Refusal::Header)
    );
    assert_eq!(
        mk("GET", API, Mode::Cors, &[("x", "a\r\nb: c")]),
        Err(Refusal::Header)
    );
    // A method that is not one of the six is not uppercased.
    assert_eq!(
        req(Mode::Cors, Credentials::Omit, "patch", API, &[]).method(),
        "patch"
    );
    assert_eq!(
        req(Mode::Cors, Credentials::Omit, "delete", API, &[]).method(),
        "DELETE"
    );
}

/// Fetch 4.9, "CORS check".
#[test]
fn the_cors_check_asks_for_the_origin_and_credentials() {
    let o = page();
    let c = |cred, hs: &[(&str, &str)]| cors_check(&o, cred, &h(hs));
    let ok = Ok(());
    let no = Err(Refusal::CorsCheck);
    assert_eq!(
        c(
            Credentials::Omit,
            &[("access-control-allow-origin", "https://app.test")]
        ),
        ok
    );
    assert_eq!(
        c(Credentials::Omit, &[("access-control-allow-origin", "*")]),
        ok
    );
    assert_eq!(
        c(
            Credentials::SameOrigin,
            &[("access-control-allow-origin", "*")]
        ),
        ok
    );
    // `*` is not enough with credentials, and nor is a name without `true`.
    assert_eq!(
        c(
            Credentials::Include,
            &[
                ("access-control-allow-origin", "*"),
                ("access-control-allow-credentials", "true")
            ]
        ),
        no
    );
    assert_eq!(
        c(
            Credentials::Include,
            &[("access-control-allow-origin", "https://app.test")]
        ),
        no
    );
    assert_eq!(
        c(
            Credentials::Include,
            &[
                ("access-control-allow-origin", "https://app.test"),
                ("access-control-allow-credentials", "TRUE")
            ]
        ),
        no
    );
    assert_eq!(
        c(
            Credentials::Include,
            &[
                ("access-control-allow-origin", "https://app.test"),
                ("access-control-allow-credentials", "true")
            ]
        ),
        ok
    );
    // A missing header, another origin, a near miss, a list, two lines.
    assert_eq!(c(Credentials::Omit, &[]), no);
    for v in [
        "https://other.test",
        "https://app.test/",
        "http://app.test",
        "https://app.test:443",
        "HTTPS://APP.TEST",
        "https://app.test.evil.test",
        "null",
        "",
        "https://app.test, https://other.test",
        "*, https://app.test",
        "**",
    ] {
        let r = c(Credentials::Omit, &[("access-control-allow-origin", v)]);
        assert_eq!(r, no, "{v:?}");
    }
    // Compared as the line is, not as a list: a trailing comma, a list of one.
    for v in [
        "https://app.test,",
        ",https://app.test",
        " , https://app.test",
    ] {
        assert_eq!(
            c(Credentials::Omit, &[("access-control-allow-origin", v)]),
            no,
            "{v:?}"
        );
    }
    let creds = &[
        ("access-control-allow-origin", "https://app.test"),
        ("access-control-allow-credentials", "true,"),
    ];
    assert_eq!(c(Credentials::Include, creds), no);
    assert_eq!(
        c(
            Credentials::Omit,
            &[
                ("access-control-allow-origin", "https://app.test"),
                ("access-control-allow-origin", "https://app.test")
            ]
        ),
        no
    );
    // A page with an opaque origin is named `null`.
    let opaque = Origin::Opaque;
    assert_eq!(
        cors_check(
            &opaque,
            Credentials::Omit,
            &h(&[("access-control-allow-origin", "null")])
        ),
        ok
    );
    assert_eq!(
        cors_check(
            &opaque,
            Credentials::Omit,
            &h(&[("access-control-allow-origin", "https://app.test")])
        ),
        no
    );
}

/// Fetch 3.1.4, "CORS-filtered response", and 4.1.
#[test]
fn a_cors_response_shows_the_safelisted_and_exposed_headers() {
    let r = cors(&[]);
    let resp = h(&[
        ("access-control-allow-origin", "https://app.test"),
        ("access-control-expose-headers", "X-Total, x-count"),
        ("content-type", "text/plain"),
        ("cache-control", "no-store"),
        ("x-total", "9"),
        ("x-count", "1"),
        ("x-secret", "no"),
        ("set-cookie", "a=b"),
        ("etag", "\"v\""),
    ]);
    let out = finish(&r, 200, resp, b"hi".to_vec()).unwrap();
    assert!(matches!(out, Filtered::Cors(_)));
    let names: Vec<_> = out.headers().unwrap().iter().map(|(n, _)| n).collect();
    assert_eq!(
        names,
        ["content-type", "cache-control", "x-total", "x-count"]
    );
    assert_eq!((out.status(), out.body()), (200, Some(&b"hi"[..])));
    // `*` exposes all but never a cookie, unless credentials are included.
    let star = h(&[
        ("access-control-allow-origin", "https://app.test"),
        ("access-control-expose-headers", "*"),
        ("x-a", "1"),
        ("set-cookie", "a=b"),
        ("set-cookie2", "a=b"),
    ]);
    let out = finish(&r, 200, star.clone(), vec![]).unwrap();
    assert_eq!(out.header("x-a"), Some("1"));
    assert_eq!(out.header("set-cookie"), None);
    assert_eq!(out.header("set-cookie2"), None);
    let creds = req(Mode::Cors, Credentials::Include, "GET", API, &[]);
    let with = h(&[
        ("access-control-allow-origin", "https://app.test"),
        ("access-control-allow-credentials", "true"),
        ("access-control-expose-headers", "*"),
        ("x-a", "1"),
    ]);
    assert_eq!(
        finish(&creds, 200, with, vec![]).unwrap().header("x-a"),
        None
    );
    // An exposed name that is a cookie stays hidden.
    let named = h(&[
        ("access-control-allow-origin", "*"),
        ("access-control-expose-headers", "Set-Cookie"),
        ("set-cookie", "a=b"),
    ]);
    assert_eq!(
        finish(&r, 200, named, vec![]).unwrap().header("set-cookie"),
        None
    );
}

/// A cross-origin `cors` response that fails the check is an error, and gives
/// the page nothing, whatever its status or body.
#[test]
fn a_failed_check_gives_the_page_nothing() {
    let r = cors(&[]);
    for status in [200, 404, 500, 0, 999] {
        assert_eq!(
            finish(&r, status, h(&[("x-a", "1")]), b"secret".to_vec()).unwrap_err(),
            Refusal::CorsCheck
        );
    }
}

/// Fetch 3.1.4, "basic filtered response": the same origin sees all but cookies.
#[test]
fn a_same_origin_response_hides_only_cookies() {
    let r = req(
        Mode::Cors,
        Credentials::Omit,
        "GET",
        "https://app.test/x",
        &[],
    );
    let out = finish(
        &r,
        201,
        h(&[("x-a", "1"), ("Set-Cookie", "a=b")]),
        b"b".to_vec(),
    )
    .unwrap();
    assert!(matches!(out, Filtered::Basic(_)));
    assert_eq!(
        (out.header("x-a"), out.header("set-cookie"), out.status()),
        (Some("1"), None, 201)
    );
}

/// Fetch 3.1.4, "opaque filtered response": status 0, no headers, no body.
#[test]
fn an_opaque_response_shows_nothing() {
    let r = req(Mode::NoCors, Credentials::Omit, "GET", API, &[]);
    let resp = h(&[
        ("content-type", "text/html"),
        ("content-length", "6"),
        ("access-control-allow-origin", "*"),
        ("set-cookie", "a=b"),
        ("x-a", "1"),
    ]);
    for status in [200, 302, 404, 500] {
        let out = finish(&r, status, resp.clone(), b"secret".to_vec()).unwrap();
        assert_eq!(out, Filtered::Opaque);
        assert_eq!(out.status(), 0);
        assert!(out.headers().is_none());
        assert!(out.body().is_none());
        for n in [
            "content-type",
            "content-length",
            "access-control-allow-origin",
            "set-cookie",
            "x-a",
            "anything",
        ] {
            assert_eq!(out.header(n), None, "{n}");
        }
        // Not even its Debug form carries a byte of it.
        let shown = format!("{out:?}");
        assert!(
            !shown.contains("secret") && !shown.contains("text/html"),
            "{shown}"
        );
    }
    // An `Access-Control-Allow-Origin` does not un-taint a `no-cors` response.
    let allowed = h(&[("access-control-allow-origin", "https://app.test")]);
    assert_eq!(
        finish(&r, 200, allowed, b"x".to_vec()).unwrap(),
        Filtered::Opaque
    );
}

/// HTML's `Cross-Origin-Resource-Policy`, as Fetch applies it to `no-cors`.
#[test]
fn the_resource_policy_can_block_an_opaque_response() {
    let r = req(Mode::NoCors, Credentials::Omit, "GET", API, &[]);
    let body = || b"x".to_vec();
    let policy = |v: &str| finish(&r, 200, h(&[("cross-origin-resource-policy", v)]), body());
    assert_eq!(policy("same-origin").unwrap_err(), Refusal::ResourcePolicy);
    assert_eq!(policy("same-site").unwrap_err(), Refusal::ResourcePolicy);
    assert_eq!(policy("cross-origin"), Ok(Filtered::Opaque));
    assert_eq!(policy("nonsense"), Ok(Filtered::Opaque));
    assert_eq!(finish(&r, 200, h(&[]), body()), Ok(Filtered::Opaque));
    // The same site (here, the same host) and scheme rules.
    let same_host = |page: &str, url: &str| {
        resource_policy_check(
            &Origin::of(page),
            url,
            &h(&[("cross-origin-resource-policy", "same-site")]),
        )
    };
    assert_eq!(same_host("https://a.test", "https://a.test:8443/x"), Ok(()));
    assert_eq!(same_host("http://a.test", "http://a.test:81/x"), Ok(()));
    assert_eq!(
        same_host("http://a.test", "https://a.test/x"),
        Err(Refusal::ResourcePolicy)
    );
    assert_eq!(same_host("https://a.test", "http://a.test/x"), Ok(()));
    assert_eq!(
        same_host("https://sub.a.test", "https://a.test/x"),
        Err(Refusal::ResourcePolicy)
    );
    // A response of the page's own origin is never blocked by it.
    let own = h(&[("cross-origin-resource-policy", "same-origin")]);
    assert_eq!(
        resource_policy_check(&page(), "https://app.test/x", &own),
        Ok(())
    );
}

/// Fetch 2.2.2: the safelist decides which requests ask first.
#[test]
fn the_safelist_decides_what_is_preflighted() {
    let ask = |m: &str, hs: &[(&str, &str)]| {
        needs_preflight(&req(Mode::Cors, Credentials::Omit, m, API, hs))
    };
    assert!(!ask("GET", &[]));
    assert!(!ask(
        "POST",
        &[("content-type", "application/x-www-form-urlencoded")]
    ));
    assert!(!ask(
        "POST",
        &[("Content-Type", "text/plain; charset=utf-8")]
    ));
    assert!(!ask(
        "POST",
        &[("content-type", "multipart/form-data; boundary=x")]
    ));
    assert!(!ask(
        "GET",
        &[
            ("accept", "*/*"),
            ("accept-language", "en-US,en;q=0.9"),
            ("content-language", "de")
        ]
    ));
    assert!(!ask("GET", &[("range", "bytes=0-99")]));
    assert!(ask("PUT", &[]));
    assert!(ask("DELETE", &[]));
    assert!(ask("PATCH", &[]));
    assert!(ask("POST", &[("content-type", "application/json")]));
    assert!(ask(
        "POST",
        &[("content-type", "text/plain, application/json")]
    ));
    assert!(ask("GET", &[("authorization", "x")]));
    assert!(ask("GET", &[("x-custom", "1")]));
    assert!(ask("GET", &[("accept", "a{b}")]));
    assert!(ask("GET", &[("accept", &"a".repeat(129))]));
    assert!(ask("GET", &[("accept-language", "en_US")]));
    assert!(ask("GET", &[("range", "bytes=0-1,5-9")]));
    assert!(ask("GET", &[("range", "bytes=-5")]));
    assert!(ask("GET", &[("range", "bytes=9-1")]));
    assert!(ask(
        "GET",
        &[("range", &format!("bytes=0-{}", "9".repeat(30)))]
    ));
    // Only a cross-origin `cors` request ever does.
    assert!(!needs_preflight(&req(
        Mode::NoCors,
        Credentials::Omit,
        "POST",
        API,
        &[]
    )));
    assert!(!needs_preflight(&req(
        Mode::Cors,
        Credentials::Omit,
        "PUT",
        "https://app.test/x",
        &[]
    )));
    // Safelisted headers past 1024 bytes together are all unsafe (2.2.2): only
    // repeated lines can reach it, since each value is at most 128 bytes.
    let long = "e".repeat(120);
    let lines: Vec<(&str, &str)> = (0..8).map(|_| ("accept", long.as_str())).collect();
    assert!(unsafe_header_names(&h(&lines)).is_empty());
    let lines: Vec<(&str, &str)> = (0..9).map(|_| ("accept", long.as_str())).collect();
    assert_eq!(unsafe_header_names(&h(&lines)), ["accept"]);
}
