//! The queue row's hostile cases, and what fails closed around them: nothing
//! this crate cannot read widens what a policy allows.

use kaicsp::{
    Directive, Error, Inline, Kind, MAX_POLICIES, MAX_SOURCES, MAX_VALUE, PolicyList, Url,
};

const PAGE: Url<'static> = Url::new("https", "example.com", "", "/");
const IMG: Url<'static> = Url::new("https", "a.test", "", "/x.png");

fn list(header: &str) -> PolicyList {
    let mut l = PolicyList::new(&PAGE);
    l.add_header(header).unwrap();
    l
}

fn allows(l: &PolicyList, kind: Kind, url: &Url<'_>) -> bool {
    l.check(kind, url, "").allowed
}

/// Every kind of check is blocked.
fn blocks_all(l: &PolicyList) -> bool {
    let fetches = [
        Kind::Script,
        Kind::Style,
        Kind::Image,
        Kind::Connect,
        Kind::Frame,
        Kind::FormAction,
        Kind::BaseUri,
        Kind::Worker,
        Kind::Object,
        Kind::Media,
        Kind::Font,
        Kind::Manifest,
    ]
    .iter()
    .all(|&k| !allows(l, k, &PAGE) && !allows(l, k, &IMG));
    let inline = [Inline::Script, Inline::Style, Inline::StyleAttr]
        .iter()
        .all(|&k| !l.check_inline(k, "n", "x").allowed);
    fetches && inline && !l.check_ancestors(&[PAGE]).allowed
}

#[test]
fn a_repeated_directive_keeps_the_first() {
    assert!(!allows(
        &list("img-src 'none'; img-src *"),
        Kind::Image,
        &IMG
    ));
    assert!(allows(
        &list("img-src *; img-src 'none'"),
        Kind::Image,
        &IMG
    ));
    assert!(!allows(
        &list("img-src 'none'; IMG-SRC *; img-src *"),
        Kind::Image,
        &IMG
    ));
    // The first wins even when it allows nothing because it cannot be read.
    assert!(!allows(
        &list("img-src a.test^; img-src *"),
        Kind::Image,
        &IMG
    ));
    assert!(!allows(
        &list("img-src bücher.test; img-src *"),
        Kind::Image,
        &IMG
    ));
    // A thousand repeats keep one list.
    let l = list(&"img-src https://a.test;".repeat(1000));
    assert_eq!(l.policies().len(), 1);
    assert_eq!(
        l.policies()[0].directive(Directive::ImgSrc).unwrap().len(),
        1
    );
    // Across policies, both count.
    assert!(!allows(
        &list("img-src *, img-src 'none'"),
        Kind::Image,
        &IMG
    ));
}

#[test]
fn none_beside_other_sources_allows_nothing() {
    for p in [
        "img-src 'none' https://a.test",
        "img-src https://a.test 'none'",
        "img-src 'none' *",
        "img-src 'NONE' 'self'",
        "img-src 'none' 'none'",
    ] {
        let l = list(p);
        assert!(!allows(&l, Kind::Image, &IMG), "{p}");
        assert!(!allows(&l, Kind::Image, &PAGE), "{p}");
        assert!(
            l.policies()[0]
                .directive(Directive::ImgSrc)
                .unwrap()
                .allows_nothing()
        );
    }
    let l = list("script-src 'none' 'unsafe-inline' 'nonce-abc' https://a.test");
    assert!(!l.check_inline(Inline::Script, "abc", "x()").allowed);
    assert!(!l.check(Kind::Script, &IMG, "abc").allowed);
}

#[test]
fn a_wildcard_does_not_match_its_own_domain() {
    let l = list("img-src *.example.com");
    let at = |h: &'static str| Url::new("https", h, "", "/");
    assert!(!allows(&l, Kind::Image, &at("example.com")));
    assert!(!allows(&l, Kind::Image, &at("EXAMPLE.COM")));
    assert!(!allows(&l, Kind::Image, &at("xexample.com")));
    assert!(!allows(&l, Kind::Image, &at("example.com.")));
    assert!(!allows(&l, Kind::Image, &at("example.com.evil.test")));
    assert!(allows(&l, Kind::Image, &at("a.example.com")));
    assert!(allows(&l, Kind::Image, &at("A.Example.Com")));
    // Wildcards anywhere else are not a host-part: the list allows nothing.
    for p in [
        "img-src *example.com",
        "img-src a.*.example.com",
        "img-src *.*.example.com",
        "img-src example.*",
        "img-src *.",
        "img-src .example.com",
        "img-src example..com",
        "img-src example.com.",
    ] {
        let l = list(&format!("{p} https://a.test"));
        assert!(!allows(&l, Kind::Image, &IMG), "{p}");
        assert!(!allows(&l, Kind::Image, &at("a.example.com")), "{p}");
    }
}

#[test]
fn a_64_kb_header_is_read_and_one_byte_more_is_refused() {
    let head = "img-src https://a.test";
    let at_cap = format!("{head}{}", " ".repeat(MAX_VALUE - head.len()));
    assert_eq!(at_cap.len(), MAX_VALUE);
    let mut l = PolicyList::new(&PAGE);
    l.add_header(&at_cap).unwrap();
    assert!(allows(&l, Kind::Image, &IMG));
    assert!(!allows(&l, Kind::Image, &PAGE));
    // One byte over: refused, and the list then blocks everything, so an
    // enforced policy too big to read never means no policy.
    let over = format!("{at_cap} ");
    let mut l = PolicyList::new(&PAGE);
    assert_eq!(l.add_header(&over), Err(Error::TooLong));
    assert!(l.blocks_everything() && blocks_all(&l));
    assert!(!l.upgrade_insecure_requests());
    // Later policies cannot undo it.
    l.add_header("img-src *").unwrap();
    assert!(!allows(&l, Kind::Image, &IMG));
    // The <meta> form the same; a report-only header is only dropped.
    let mut l = PolicyList::new(&PAGE);
    assert_eq!(l.add_meta(&over), Err(Error::TooLong));
    assert!(blocks_all(&l));
    let mut l = PolicyList::new(&PAGE);
    assert_eq!(l.add_report_only_header(&over), Err(Error::TooLong));
    assert!(!l.blocks_everything() && allows(&l, Kind::Image, &IMG));
    // A megabyte is refused the same way.
    let mut l = PolicyList::new(&PAGE);
    assert_eq!(
        l.add_header(&"img-src *".repeat(120_000)),
        Err(Error::TooLong)
    );
    assert!(blocks_all(&l));
}

#[test]
fn too_many_sources_or_policies_block_everything() {
    // 64 KB of sources is more than MAX_SOURCES.
    let srcs: String = (0..3000).map(|i| format!(" h{i}.test")).collect();
    let header = format!("img-src{srcs}");
    assert!(header.len() <= MAX_VALUE);
    let mut l = PolicyList::new(&PAGE);
    assert_eq!(l.add_header(&header), Err(Error::TooMany));
    assert!(blocks_all(&l));
    // At the cap it is read.
    let srcs: String = (0..MAX_SOURCES).map(|i| format!(" h{i}.test")).collect();
    let l = list(&format!("img-src{srcs}"));
    let last = format!("h{}.test", MAX_SOURCES - 1);
    assert!(allows(&l, Kind::Image, &Url::new("https", &last, "", "/")));
    // Policies past MAX_POLICIES, split at commas.
    let many = "img-src *,".repeat(MAX_POLICIES + 1);
    let mut l = PolicyList::new(&PAGE);
    assert_eq!(l.add_header(&many), Err(Error::TooMany));
    assert!(blocks_all(&l));
    let mut l = PolicyList::new(&PAGE);
    l.add_header(&"img-src *,".repeat(MAX_POLICIES)).unwrap();
    assert!(allows(&l, Kind::Image, &IMG));
    // Commas with nothing between them are no policies.
    let l = list(&",".repeat(MAX_VALUE));
    assert!(l.policies().is_empty() && allows(&l, Kind::Image, &IMG));
}

#[test]
fn non_ascii_in_a_host_allows_nothing() {
    // In the policy: the whole list allows nothing (the standard would drop
    // the directive and fall back to default-src *).
    for p in [
        "default-src *; img-src https://a.test bücher.test",
        "default-src *; img-src https://a.test https://bücher.test",
        "default-src *; img-src https://a.test *.bücher.test",
        "default-src *; img-src https://a.test\u{a0}https://b.test",
        "default-src *; img-src https://a.test https://a.test/ü",
    ] {
        let l = list(p);
        assert!(!allows(&l, Kind::Image, &IMG), "{p}");
        assert!(allows(&l, Kind::Connect, &IMG), "{p}");
    }
    // In a default-src, everything that falls back to it.
    let l = list("default-src 'self' bücher.test");
    assert!(!allows(&l, Kind::Image, &PAGE) && !allows(&l, Kind::Script, &PAGE));
    // The punycode form is the host.
    let l = list("img-src xn--bcher-kva.test");
    assert!(allows(
        &l,
        Kind::Image,
        &Url::new("https", "xn--bcher-kva.test", "", "/")
    ));
    // In the URL: a host the URL parser cannot leave matches nothing at all.
    let l = list("img-src * https: bücher.test 'self'");
    for host in [
        "bücher.test",
        "b\u{0}.test",
        "a b.test",
        "a.test/x",
        "a.test:1",
        "[::1",
    ] {
        assert!(
            !allows(&l, Kind::Image, &Url::new("https", host, "", "/")),
            "{host:?}"
        );
    }
    // In a directive name: the policy blocks everything.
    let l = list("ímg-src *");
    assert!(l.policies()[0].blocks_everything() && blocks_all(&l));
}

#[test]
fn a_nonce_with_bad_base64_allows_nothing() {
    for bad in [
        "'nonce-ab$c'",
        "'nonce-'",
        "'nonce-a=b'",
        "'nonce-abc==='",
        "'nonce-abc",
        "'nonce-ab c'",
        "'nonce-é'",
        "'sha256-***'",
        "'sha256-'",
        "'sha512-a=b'",
    ] {
        let l = list(&format!("script-src 'unsafe-inline' https://a.test {bad}"));
        let s = l.policies()[0].directive(Directive::ScriptSrc).unwrap();
        assert!(s.allows_nothing(), "{bad}");
        // 'unsafe-inline' does not come back because the nonce was unreadable.
        assert!(!l.check_inline(Inline::Script, "", "x()").allowed, "{bad}");
        assert!(
            !l.check_inline(Inline::Script, "ab$c", "x()").allowed,
            "{bad}"
        );
        assert!(!l.check(Kind::Script, &IMG, "").allowed, "{bad}");
    }
    // Well-formed ones, padding and the url-safe alphabet included.
    for (good, nonce) in [
        ("'nonce-abc=='", "abc=="),
        ("'nonce-a-b_c+/='", "a-b_c+/="),
        ("'Nonce-abc'", "abc"),
    ] {
        let l = list(&format!("script-src {good}"));
        assert!(
            l.check_inline(Inline::Script, nonce, "x()").allowed,
            "{good}"
        );
        assert!(
            !l.check_inline(Inline::Script, "abc=", "x()").allowed,
            "{good}"
        );
    }
}

#[test]
fn javascript_urls_are_script_not_fetches() {
    let js = Url::new("javascript", "", "", "alert(1)");
    let js_upper = Url::new("JavaScript", "", "", "alert(1)");
    for p in ["script-src javascript:", "script-src JAVASCRIPT: *"] {
        let l = list(p);
        assert!(!allows(&l, Kind::Script, &js) && !allows(&l, Kind::Script, &js_upper));
        assert!(
            !l.check_inline(Inline::JavascriptUrl, "", "alert(1)")
                .allowed,
            "{p}"
        );
    }
    for p in ["default-src *", "default-src * javascript: 'self'"] {
        let l = list(p);
        for k in [Kind::Script, Kind::Frame, Kind::Image, Kind::Connect] {
            assert!(
                !allows(&l, k, &js) && !allows(&l, k, &js_upper),
                "{p} {k:?}"
            );
        }
        assert!(
            !l.check_inline(Inline::JavascriptUrl, "", "alert(1)")
                .allowed,
            "{p}"
        );
    }
    let l = list("form-action javascript:; base-uri javascript:");
    assert!(!allows(&l, Kind::FormAction, &js) && !allows(&l, Kind::BaseUri, &js));
    // Only 'unsafe-inline' runs one.
    let l = list("script-src 'unsafe-inline' javascript:");
    assert!(
        l.check_inline(Inline::JavascriptUrl, "", "alert(1)")
            .allowed
    );
    // An ancestor or a page that claims it is opaque.
    let l = list("frame-ancestors javascript: *");
    assert!(!l.check_ancestors(&[js]).allowed);
}

#[test]
fn an_empty_policy_restricts_nothing() {
    for v in ["", " ", "\t\r\n", ";", ",", " , ; ", "unknown-thing x"] {
        let mut l = PolicyList::new(&PAGE);
        l.add_header(v).unwrap();
        l.add_report_only_header(v).unwrap();
        if !v.contains(',') {
            l.add_meta(v).unwrap();
        }
        assert!(l.policies().is_empty(), "{v:?}");
        assert!(allows(&l, Kind::Script, &IMG), "{v:?}");
        let i = l.check_inline(Inline::Script, "", "x()");
        assert!(i.allowed && !i.report_only_blocked, "{v:?}");
    }
    // <meta> is one policy, not split at commas, so a comma there is a
    // directive name that is not one.
    let mut l = PolicyList::new(&PAGE);
    l.add_meta(" , ; ").unwrap();
    assert!(blocks_all(&l));
    // An empty source list is not an empty policy: it allows nothing.
    let l = list("img-src");
    assert!(!allows(&l, Kind::Image, &IMG) && !allows(&l, Kind::Image, &PAGE));
    let l = list("img-src ;");
    assert!(!allows(&l, Kind::Image, &IMG));
}

#[test]
fn semicolons_alone_are_no_policy() {
    let full = ";".repeat(MAX_VALUE);
    for v in [";;;", " ;;; ", ";\t;\n;", full.as_str()] {
        let l = list(v);
        assert!(l.policies().is_empty());
        assert!(allows(&l, Kind::Image, &IMG));
    }
    let l = list(";;;img-src 'none';;;");
    assert!(!allows(&l, Kind::Image, &IMG));
}

#[test]
fn a_malformed_directive_name_blocks_everything() {
    for p in [
        "script-src: 'self'",
        "default-src'self'",
        "img-src *; scr\u{7f}ipt-src 'none'",
        "img_src *",
        "'self'",
        "https://a.test",
        // A common typo, and fail-closed by design where browsers ignore the
        // piece: the comma starts a policy named https://cdn.test.
        "script-src 'self', https://cdn.test",
    ] {
        let l = list(p);
        assert!(blocks_all(&l), "{p:?}");
    }
    // In a report-only header it blocks nothing.
    let mut l = PolicyList::new(&PAGE);
    l.add_report_only_header("script-src: 'self'").unwrap();
    let v = l.check(Kind::Image, &IMG, "");
    assert!(v.allowed && v.report_only_blocked);
}

#[test]
fn malformed_urls_match_nothing() {
    let l = list("img-src * https: data: 'self' a.test:*");
    let bad = [
        Url::new("https", "a.test", "99999", "/"),
        Url::new("https", "a.test", "8o", "/"),
        Url::new("https", "a.test", "-1", "/"),
        Url::new("https", "", "", "/"),
        Url::new("https", "a.test", "", "/a\nb"),
        Url::new("https", "a.test", "", "/é"),
        Url::new("", "a.test", "", "/"),
        Url::new("1https", "a.test", "", "/"),
        Url::new("ht tps", "a.test", "", "/"),
        Url::new("data", "", "1", "x"),
    ];
    for u in bad {
        assert!(!allows(&l, Kind::Image, &u), "{u:?}");
    }
    assert!(allows(
        &l,
        Kind::Image,
        &Url::new("https", "a.test", "443", "/")
    ));
    assert!(allows(
        &l,
        Kind::Image,
        &Url::new("data", "", "", "image/png,a b")
    ));
    // An origin that is not well formed is opaque: 'self' matches nothing.
    let mut l = PolicyList::new(&Url::new("https", "exa mple.com", "", "/"));
    l.add_header("img-src 'self'").unwrap();
    assert!(!allows(
        &l,
        Kind::Image,
        &Url::new("https", "exa mple.com", "", "/")
    ));
}

#[test]
fn paths_the_url_parser_never_leaves_match_nothing() {
    // A browser resolves each to /secret.js (or drops the rest), outside
    // /img/, and blocks it; here the URL is refused, so not even *, a scheme
    // or 'self' reads it.
    let l = list("script-src cdn.test/img/ 'nonce-n'; img-src * https: 'self' cdn.test");
    let at = |p: &'static str| Url::new("https", "cdn.test", "", p);
    for p in [
        "/img/../secret.js",
        "/img/%2e%2e/secret.js",
        "/img/%2E%2E/secret.js",
        "/img/.%2e/secret.js",
        "/img/%2e./secret.js",
        "/img/./../secret.js",
        "/img/..\\secret.js",
        "/img\\..\\secret.js",
        "/img/..",
        "/img/./a.js",
        "/img/%2e/a.js",
        "/img/a.js?x",
        "/img/a.js#x",
        "img/a.js",
        "",
    ] {
        assert!(!allows(&l, Kind::Script, &at(p)), "{p:?}");
        assert!(!allows(&l, Kind::Image, &at(p)), "{p:?}");
        let mine = Url::new("https", "example.com", "", p);
        assert!(!allows(&l, Kind::Image, &mine), "{p:?}");
        let http = Url::new("http", "cdn.test", "", p);
        assert!(!allows(&l, Kind::Image, &http), "{p:?}");
    }
    // A nonce still allows the script, as the standard checks it first.
    assert!(l.check(Kind::Script, &at("/img/../secret.js"), "n").allowed);
    // Dots that are not a whole segment, and an encoded slash, are a path.
    for p in [
        "/img/a.js",
        "/img/..a.js",
        "/img/a../b.js",
        "/img/.../a.js",
        "/img/%2e%2e%2fa.js",
    ] {
        assert!(allows(&l, Kind::Script, &at(p)), "{p:?}");
    }
    // Only %2e is a dot: another %2 escape is a segment's own text.
    for p in ["/%2f/", "/%2a%2a/", "/%2F./"] {
        assert!(allows(&l, Kind::Image, &at(p)), "{p:?}");
    }
    // The same for every special scheme with a host, not only http(s).
    for s in ["ws", "wss", "ftp"] {
        let l = list(&format!("connect-src {s}://chat.test/rooms/; img-src {s}:"));
        let at = |p| Url::new(s, "chat.test", "", p);
        for p in [
            "/rooms/../admin",
            "/rooms/%2e%2e/admin",
            "/rooms/./a",
            "/rooms/..\\admin",
            "/rooms/a?x",
        ] {
            assert!(!allows(&l, Kind::Connect, &at(p)), "{s} {p:?}");
            assert!(!allows(&l, Kind::Image, &at(p)), "{s} {p:?}");
        }
        assert!(allows(&l, Kind::Connect, &at("/rooms/a")), "{s}");
        assert!(allows(&l, Kind::Image, &at("/rooms/a")), "{s}");
    }
    // An opaque URL's path is its scheme's own.
    let l = list("img-src data:");
    assert!(allows(&l, Kind::Image, &Url::new("data", "", "", "./../x")));
    // A document at such a URL has an opaque origin: 'self' matches nothing.
    let mut l = PolicyList::new(&Url::new("https", "example.com", "", "/a/../b"));
    l.add_header("img-src 'self'").unwrap();
    assert!(!allows(&l, Kind::Image, &PAGE));
}

#[test]
fn a_check_is_linear_in_the_url() {
    // The caps at their worst: 32 policies of 2,048 host-sources, each
    // naming the URL's host so that its path is compared, against a 2 MB
    // path of a million segments. Every policy allows (by its last source),
    // so every source is read. Re-splitting the path per source is ~69 G
    // steps; counting it once per check is a few million.
    let srcs = format!("{} cdn.test/a/", " cdn.test/b/".repeat(MAX_SOURCES - 1));
    let mut l = PolicyList::new(&PAGE);
    for _ in 0..MAX_POLICIES {
        l.add_header(&format!("img-src{srcs}")).unwrap();
    }
    let path = "/a".repeat(1 << 20);
    let url = Url::new("https", "cdn.test", "", &path);
    let t = std::time::Instant::now();
    assert!(allows(&l, Kind::Image, &url));
    let took = t.elapsed();
    assert!(took < std::time::Duration::from_secs(10), "{took:?}");
}

#[test]
fn a_comma_is_no_path_part() {
    // <meta> is not split at commas, so the comma reaches the path: CSP3's
    // path-part has none, and the list allows nothing.
    let lib = Url::new("https", "cdn.test", "", "/lib,v2/a.js");
    let ok = Url::new("https", "cdn.test", "", "/ok/a.js");
    let mut l = PolicyList::new(&PAGE);
    l.add_meta("script-src https://cdn.test/lib,v2/ https://cdn.test/ok/")
        .unwrap();
    assert!(!allows(&l, Kind::Script, &lib) && !allows(&l, Kind::Script, &ok));
    // Percent-encoded, it is a path, and the URL's comma matches it.
    let mut l = PolicyList::new(&PAGE);
    l.add_meta("script-src https://cdn.test/lib%2Cv2/").unwrap();
    assert!(allows(&l, Kind::Script, &lib));
    // In a header the comma ends the policy, and what follows is no directive.
    assert!(blocks_all(&list("script-src https://cdn.test/lib,v2/")));
}

#[test]
fn frame_ancestors_compares_origins_only() {
    // An origin parsed as a URL has the path /, so a source with a deeper
    // path matches no ancestor, whatever path the caller passes.
    let l = list("frame-ancestors https://partner.test/embed/");
    for p in ["/embed/x", "/embed/", "/", ""] {
        let a = Url::new("https", "partner.test", "", p);
        assert!(!l.check_ancestors(&[a]).allowed, "{p:?}");
    }
    // And the ancestor's own path, even one the URL parser never leaves, is
    // not read.
    let l = list("frame-ancestors https://partner.test/");
    for p in ["", "/", "/embed/x", "/a/../b", "x?y"] {
        let a = Url::new("https", "partner.test", "", p);
        assert!(l.check_ancestors(&[a]).allowed, "{p:?}");
    }
}

#[test]
fn sandbox_is_a_flag_the_caller_must_honour() {
    // A header of sandbox alone is a policy: the caller sandboxes the
    // document (so no script runs there); no check here applies it.
    for h in [
        "sandbox",
        "SANDBOX allow-scripts",
        "img-src *; sandbox",
        "sandbox; sandbox x",
    ] {
        let l = list(h);
        assert!(l.sandbox() && l.policies().len() == 1, "{h}");
        let p = &l.policies()[0];
        assert!(
            p.sandbox() && p.directive(Directive::Sandbox).is_some(),
            "{h}"
        );
    }
    assert!(list("img-src *, sandbox").sandbox());
    assert!(!list("img-src *; upgrade-insecure-requests").sandbox());
    assert!(!PolicyList::new(&PAGE).sandbox());
    // Not from <meta> (CSP3 3.3), and not enforced when report-only.
    let mut l = PolicyList::new(&PAGE);
    l.add_meta("sandbox").unwrap();
    assert!(l.policies().is_empty() && !l.sandbox());
    l.add_report_only_header("sandbox").unwrap();
    assert!(l.policies()[0].sandbox() && !l.sandbox());
    // Beside a directive it reads, a <meta> keeps its policy, less sandbox.
    let mut l = PolicyList::new(&PAGE);
    l.add_meta("img-src 'none'; sandbox").unwrap();
    let p = &l.policies()[0];
    assert!(!p.sandbox() && p.directive(Directive::Sandbox).is_none());
    assert!(!l.sandbox() && !allows(&l, Kind::Image, &IMG));
    // An enforced value that cannot be read might have held one.
    let mut l = PolicyList::new(&PAGE);
    let long = format!("sandbox{}", " ".repeat(MAX_VALUE));
    assert_eq!(l.add_header(&long), Err(Error::TooLong));
    assert!(l.sandbox());
    assert!(list("script-src: 'self'; sandbox").sandbox());
    let mut l = PolicyList::new(&PAGE);
    l.add_report_only_header("script-src: 'self'; sandbox")
        .unwrap();
    assert!(!l.sandbox());
    // A <meta> that cannot be read sets it too, though a <meta> never
    // sandboxes: the caller reads it after the headers and before any <meta>.
    for meta in [long.as_str(), "script-src: 'self'"] {
        let mut l = list("img-src *");
        assert!(!l.sandbox());
        let _ = l.add_meta(meta);
        assert!(l.sandbox(), "{meta:.16}");
    }
}

#[test]
fn the_caps_are_exact_and_shared() {
    let hosts = |from: usize, n: usize| -> String {
        (from..from + n).map(|i| format!(" h{i}.test")).collect()
    };
    let last = format!("h{}.test", MAX_SOURCES - 1);
    let last = Url::new("https", &last, "", "/");
    // One source over the cap is refused.
    let mut l = PolicyList::new(&PAGE);
    let over = format!("img-src{}", hosts(0, MAX_SOURCES + 1));
    assert_eq!(l.add_header(&over), Err(Error::TooMany));
    assert!(blocks_all(&l));
    // The cap is the policy's, over all its directives.
    let half = MAX_SOURCES / 2;
    let two = |n| format!("img-src{}; script-src{}", hosts(0, half), hosts(half, n));
    let mut l = PolicyList::new(&PAGE);
    assert_eq!(l.add_header(&two(half + 1)), Err(Error::TooMany));
    assert!(blocks_all(&l));
    let l = list(&two(half));
    assert!(allows(&l, Kind::Script, &last));
    // Report-only policies count toward the policy cap.
    let mut l = PolicyList::new(&PAGE);
    l.add_report_only_header(&"img-src 'none',".repeat(MAX_POLICIES / 2))
        .unwrap();
    l.add_header(&"img-src *,".repeat(MAX_POLICIES / 2))
        .unwrap();
    assert_eq!(l.policies().len(), MAX_POLICIES);
    assert!(allows(&l, Kind::Image, &IMG));
    assert_eq!(l.add_header("img-src *"), Err(Error::TooMany));
    assert!(blocks_all(&l));
    // A report-only value is dropped from the policy past the cap on; the
    // ones before it are kept, and the list blocks nothing for it.
    let mut l = PolicyList::new(&PAGE);
    l.add_header(&"img-src *,".repeat(MAX_POLICIES - 1))
        .unwrap();
    let ro = "img-src 'none', script-src 'none'";
    assert_eq!(l.add_report_only_header(ro), Err(Error::TooMany));
    assert_eq!(l.policies().len(), MAX_POLICIES);
    assert!(!l.blocks_everything());
    let v = l.check(Kind::Image, &IMG, "");
    assert!(v.allowed && v.report_only_blocked);
    let v = l.check(Kind::Script, &IMG, "");
    assert!(v.allowed && !v.report_only_blocked);
}

#[test]
fn vertical_tab_is_not_whitespace_and_form_feed_is() {
    // ASCII whitespace is tab, LF, FF, CR and space. VT is part of a name.
    let l = list("img-src\x0b*");
    assert!(l.policies()[0].blocks_everything() && blocks_all(&l));
    let l = list("img-src\x0c*");
    assert!(allows(&l, Kind::Image, &IMG));
    assert_eq!(
        l.policies()[0].directive(Directive::ImgSrc).unwrap().len(),
        1
    );
    // Between sources: VT joins them into no source, FF splits them.
    let b = Url::new("https", "b.test", "", "/");
    let l = list("img-src https://a.test\x0bhttps://b.test");
    assert!(!allows(&l, Kind::Image, &IMG) && !allows(&l, Kind::Image, &b));
    let l = list("img-src https://a.test\x0chttps://b.test");
    assert!(allows(&l, Kind::Image, &IMG) && allows(&l, Kind::Image, &b));
}

#[test]
fn a_top_level_document_is_refused_when_everything_is() {
    // No ancestors is allowed, even under frame-ancestors 'none' ...
    assert!(list("frame-ancestors 'none'").check_ancestors(&[]).allowed);
    // ... but not when the list blocks everything: an enforced value refused,
    let mut l = PolicyList::new(&PAGE);
    assert_eq!(
        l.add_header(&" ".repeat(MAX_VALUE + 1)),
        Err(Error::TooLong)
    );
    assert!(!l.check_ancestors(&[]).allowed);
    // or a policy with a malformed name.
    assert!(
        !list("img-src *; frame-ancestors: *")
            .check_ancestors(&[])
            .allowed
    );
    // Report-only, it is only reported.
    let mut l = PolicyList::new(&PAGE);
    l.add_report_only_header("frame-ancestors: *").unwrap();
    let v = l.check_ancestors(&[]);
    assert!(v.allowed && v.report_only_blocked);
}
