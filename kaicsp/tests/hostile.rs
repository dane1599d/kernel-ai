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
