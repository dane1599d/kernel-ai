//! The standard's cases, one table row each, citing the section of CSP Level 3
//! (W3C Working Draft) it comes from. Section numbers move between drafts, so
//! each row names the algorithm too. Rows marked "stricter" are where this
//! crate fails closed and the standard allows (see the crate's docs).

use kaicsp::{Inline, Kind, PolicyList, Url};

/// "scheme://host:port/path" or "scheme:path" as four strings.
fn u(s: &str) -> Url<'_> {
    let (scheme, rest) = s.split_once(':').unwrap();
    let Some(rest) = rest.strip_prefix("//") else {
        return Url::new(scheme, "", "", rest);
    };
    let (auth, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let (host, port) = match auth.rfind(':') {
        Some(i) if !auth[i..].contains(']') => (&auth[..i], &auth[i + 1..]),
        _ => (auth, ""),
    };
    Url::new(scheme, host, port, path)
}

type Row = (&'static str, &'static str, Kind, &'static str, bool);

fn run(origin: &str, rows: &[Row]) {
    for &(sec, policy, kind, url, want) in rows {
        let mut l = PolicyList::new(&u(origin));
        l.add_header(policy).unwrap();
        let v = l.check(kind, &u(url), "");
        assert_eq!(v.allowed, want, "{sec}: `{policy}` {kind:?} {url}");
        assert!(!v.report_only_blocked);
    }
}

use Kind::{
    BaseUri, Connect, Font, FormAction, Frame, Image, Manifest, Media, Object, Script, Style,
    Worker,
};

#[rustfmt::skip]
const FROM_HTTPS: &[Row] = &[
    // 6.7.2.7 step 1: "*" is any HTTP(S) URL, or the page's own scheme.
    ("6.7.2.7 url matches expression: * and https", "img-src *", Image, "https://cdn.test/a.png", true),
    ("6.7.2.7 url matches expression: * and http", "img-src *", Image, "http://cdn.test/a.png", true),
    ("6.7.2.7 url matches expression: * is not data:", "img-src *", Image, "data:image/png,x", false),
    ("6.7.2.7 url matches expression: * is not blob:", "img-src *", Image, "blob:https://example.com/1", false),
    ("6.7.2.7 url matches expression: * is not wss: (Fetch sends it as https)", "connect-src *", Connect, "wss://chat.test/", false),
    ("6.7.2.7 url matches expression: * is no host-part, so an IP matches", "img-src *", Image, "https://10.0.0.1/", true),
    // 6.7.2.8 scheme-part matching, with the secure upgrades.
    ("6.7.2.8 scheme-part: data:", "img-src data:", Image, "data:image/png,x", true),
    ("6.7.2.8 scheme-part: https: is not http", "img-src https:", Image, "http://cdn.test/", false),
    ("6.7.2.8 scheme-part: http: upgrades to https", "img-src http:", Image, "https://cdn.test/", true),
    ("6.7.2.8 scheme-part: any case", "img-src HTTPS:", Image, "HTTPS://cdn.test/", true),
    ("6.7.2.8 scheme-part: any case, either side", "img-src HTTPS:", Image, "https://cdn.test/", true),
    ("6.7.2.8 scheme-part: ws: upgrades to wss", "connect-src ws:", Connect, "wss://chat.test/", true),
    ("6.7.2.8 scheme-part: ws: matches https (Fetch's form)", "connect-src ws:", Connect, "https://chat.test/", true),
    ("6.7.2.8 scheme-part: wss: is not ws", "connect-src wss:", Connect, "ws://chat.test/", false),
    ("6.7.2.8 scheme-part: wss: matches https", "connect-src wss:", Connect, "https://chat.test/", true),
    ("6.7.2.8 scheme-part: wss: is not http", "connect-src wss:", Connect, "http://chat.test/", false),
    ("6.7.2.8 scheme-part: https: is not wss", "connect-src https:", Connect, "wss://chat.test/", false),
    // 6.7.2.9 host-part matching.
    ("6.7.2.9 host-part: *. matches a subdomain", "img-src *.example.com", Image, "https://a.example.com/", true),
    ("6.7.2.9 host-part: *. matches a deeper one", "img-src *.example.com", Image, "https://a.b.example.com/", true),
    ("6.7.2.9 host-part: *. does not match the domain itself", "img-src *.example.com", Image, "https://example.com/", false),
    ("6.7.2.9 host-part: *. is a label boundary", "img-src *.example.com", Image, "https://badexample.com/", false),
    ("6.7.2.9 host-part: *. is a suffix", "img-src *.example.com", Image, "https://example.com.evil.test/", false),
    ("6.7.2.9 host-part: any case", "img-src CDN.test", Image, "https://cdn.TEST/", true),
    ("6.7.2.9 host-part: another host", "img-src cdn.test", Image, "https://cdn2.test/", false),
    ("6.7.2.9 host-part: * host", "img-src https://*", Image, "https://any.test/", true),
    ("6.7.2.9 host-part: an IP address is not a domain", "img-src https://*", Image, "https://10.0.0.1/", false),
    ("6.7.2.9 host-part: nor written out", "img-src 10.0.0.1", Image, "https://10.0.0.1/", false),
    ("6.7.2.9 host-part: nor IPv6", "img-src https://*", Image, "https://[::1]/", false),
    // 6.7.2.7 step 3: a schemeless host-source takes the page's scheme.
    ("6.7.2.7 schemeless host-source: the page's https", "img-src cdn.test", Image, "https://cdn.test/", true),
    ("6.7.2.7 schemeless host-source: not down to http", "img-src cdn.test", Image, "http://cdn.test/", false),
    ("6.7.2.7 host-source with http: upgrades", "img-src http://cdn.test", Image, "https://cdn.test/", true),
    ("6.7.2.7 host-source with https: not http", "img-src https://cdn.test", Image, "http://cdn.test/", false),
    ("6.7.2.7 host-source: a URL with no host", "img-src cdn.test", Image, "data:cdn.test", false),
    // 6.7.2.10 port-part matching.
    ("6.7.2.10 port-part: none written, the default port", "img-src cdn.test", Image, "https://cdn.test:443/", true),
    ("6.7.2.10 port-part: none written, another port", "img-src cdn.test", Image, "https://cdn.test:8443/", false),
    ("6.7.2.10 port-part: the port", "img-src cdn.test:8443", Image, "https://cdn.test:8443/", true),
    ("6.7.2.10 port-part: not another", "img-src cdn.test:8443", Image, "https://cdn.test:8444/", false),
    ("6.7.2.10 port-part: *", "img-src cdn.test:*", Image, "https://cdn.test:9/", true),
    ("6.7.2.10 port-part: the scheme's default", "img-src cdn.test:443", Image, "https://cdn.test/", true),
    ("6.7.2.10 port-part: leading zeros are the number", "img-src cdn.test:0443", Image, "https://cdn.test/", true),
    ("6.7.2.10 port-part: 80 is not https's default", "img-src http://cdn.test:80", Image, "https://cdn.test/", false),
    ("6.7.2.10 port-part: past 65535 matches nothing", "img-src cdn.test:99999", Image, "https://cdn.test:9999/", false),
    // 6.7.2.11 path-part matching.
    ("6.7.2.11 path-part: a directory", "img-src cdn.test/img/", Image, "https://cdn.test/img/a.png", true),
    ("6.7.2.11 path-part: a directory, deeper", "img-src cdn.test/img/", Image, "https://cdn.test/img/x/a.png", true),
    ("6.7.2.11 path-part: a directory is not the bare name", "img-src cdn.test/img/", Image, "https://cdn.test/img", false),
    ("6.7.2.11 path-part: a directory is by segment", "img-src cdn.test/img/", Image, "https://cdn.test/images/a.png", false),
    ("6.7.2.11 path-part: an exact file", "img-src cdn.test/img/a.png", Image, "https://cdn.test/img/a.png", true),
    ("6.7.2.11 path-part: exact, not below it", "img-src cdn.test/img/a.png", Image, "https://cdn.test/img/a.png/x", false),
    ("6.7.2.11 path-part: exact, not a longer name", "img-src cdn.test/img/a.png", Image, "https://cdn.test/img/a.pngx", false),
    ("6.7.2.11 path-part: case-sensitive", "img-src cdn.test/A", Image, "https://cdn.test/a", false),
    ("6.7.2.11 path-part: percent-decoded both sides", "img-src cdn.test/a%20b", Image, "https://cdn.test/a%20b", true),
    ("6.7.2.11 path-part: decoded per piece", "img-src cdn.test/%61", Image, "https://cdn.test/a", true),
    ("6.7.2.11 path-part: an encoded slash is not a separator", "img-src cdn.test/a%2fb", Image, "https://cdn.test/a/b", false),
    ("6.7.2.11 path-part: / is every path", "img-src cdn.test/", Image, "https://cdn.test/any/deep/x", true),
    // 6.7.2.7 step 4: 'self'.
    ("6.7.2.7 'self': the same origin", "img-src 'self'", Image, "https://example.com/x", true),
    ("6.7.2.7 'self': the same origin, written out", "img-src 'self'", Image, "HTTPS://EXAMPLE.com:443/x", true),
    ("6.7.2.7 'self': any case", "img-src 'SELF'", Image, "https://example.com/x", true),
    ("6.7.2.7 'self': not another port", "img-src 'self'", Image, "https://example.com:8443/x", false),
    ("6.7.2.7 'self': no downgrade", "img-src 'self'", Image, "http://example.com/x", false),
    ("6.7.2.7 'self': not a subdomain", "img-src 'self'", Image, "https://a.example.com/", false),
    ("6.7.2.7 'self': wss on the same host", "connect-src 'self'", Connect, "wss://example.com/", true),
    ("6.7.2.7 'self': not ws from https", "connect-src 'self'", Connect, "ws://example.com/", false),
    ("6.7.2.7 'self': stricter, a blob: URL's origin is opaque here", "img-src 'self'", Image, "blob:https://example.com/1", false),
    // 6.7.2.6 Does url match source list.
    ("6.7.2.6 source list: empty matches nothing", "img-src", Image, "https://example.com/", false),
    ("6.7.2.6 source list: 'none'", "img-src 'none'", Image, "https://example.com/", false),
    ("6.7.2.6 source list: stricter, 'none' beside others", "img-src 'none' https://cdn.test", Image, "https://cdn.test/", false),
    ("6.7.2.6 source list: any expression", "img-src https://a.test https://b.test", Image, "https://b.test/", true),
    ("6.7.2.6 source list: unknown keywords are inert", "img-src 'unsafe-eval' https://b.test", Image, "https://b.test/", true),
    // 6.8.3 Get the fallback list, 6.8.4 Should fetch directive execute.
    ("6.8.4 the effective directive governs", "default-src 'none'; img-src *", Image, "https://cdn.test/", true),
    ("6.8.4 others fall back", "default-src 'none'; img-src *", Script, "https://cdn.test/a.js", false),
    ("6.1.3 default-src for scripts", "default-src *", Script, "https://cdn.test/a.js", true),
    ("6.1.3 default-src for styles", "default-src 'self'", Style, "https://cdn.test/a.css", false),
    ("6.1.3 default-src for connect", "default-src 'self'", Connect, "https://example.com/api", true),
    ("6.8.3 script-src before default-src", "default-src 'none'; script-src *", Script, "https://cdn.test/a.js", true),
    ("6.8.3 script-src-elem before script-src", "script-src 'none'; script-src-elem *", Script, "https://cdn.test/a.js", true),
    ("6.8.3 script-src-elem before script-src, narrower", "script-src-elem 'none'; script-src *", Script, "https://cdn.test/a.js", false),
    ("6.8.3 style-src-elem before style-src", "style-src 'none'; style-src-elem https:", Style, "https://cdn.test/a.css", true),
    ("6.8.3 frame-src through child-src", "default-src *; child-src 'none'", Frame, "https://cdn.test/", false),
    ("6.8.3 frame-src before child-src", "child-src 'none'; frame-src *", Frame, "https://cdn.test/", true),
    ("6.8.4 no directive in the list, no restriction", "img-src 'none'", Connect, "https://cdn.test/", true),
    ("6.4.1 form-action has no fallback", "default-src 'none'", FormAction, "https://evil.test/", true),
    ("6.4.1 form-action", "form-action 'self'", FormAction, "https://evil.test/", false),
    ("6.4.1 form-action, the same origin", "form-action 'self'", FormAction, "https://example.com/post", true),
    ("6.3.1 base-uri has no fallback", "default-src 'none'", BaseUri, "https://evil.test/", true),
    ("6.3.1 base-uri", "base-uri 'self'", BaseUri, "https://evil.test/", false),
    ("6.3.1 base-uri, the same origin", "base-uri 'self'", BaseUri, "https://example.com/", true),
    // 2.2.1 Parse a serialized CSP.
    ("2.2.1 parse: names in any case", "IMG-SRC 'none'", Image, "https://cdn.test/", false),
    ("2.2.1 parse: a repeated directive, the first wins", "img-src 'none'; img-src *", Image, "https://cdn.test/", false),
    ("2.2.1 parse: repeated in another case", "img-src *; Img-Src 'none'", Image, "https://cdn.test/", true),
    ("2.2.1 parse: empty tokens and whitespace", " ; ;\timg-src\t*  ;; ", Image, "https://cdn.test/", true),
    ("2.2.1 parse: an unknown directive is ignored", "unknown-directive 'none'", Image, "https://cdn.test/", true),
    // 2.2.2 Parse a response's policies: commas split, each must allow.
    ("2.2.2 several policies: each must allow", "img-src *, img-src 'none'", Image, "https://cdn.test/", false),
    ("2.2.2 several policies: the narrower wins", "img-src https://a.test https://b.test, img-src https://a.test", Image, "https://b.test/", false),
    ("2.2.2 several policies: both allow", "img-src https://a.test https://b.test, img-src https://a.test", Image, "https://a.test/", true),
];

#[test]
fn url_matching_from_an_https_page() {
    run("https://example.com/page", FROM_HTTPS);
}

#[rustfmt::skip]
const MORE_KINDS: &[Row] = &[
    // 6.8.3 Get the fallback list: worker-src, child-src, script-src, default-src.
    ("6.8.3 worker-src governs workers", "script-src 'self'; worker-src 'none'", Worker, "https://example.com/w.js", false),
    ("6.8.3 worker-src before child-src", "child-src 'none'; worker-src 'self'", Worker, "https://example.com/w.js", true),
    ("6.8.3 child-src before script-src", "script-src *; child-src 'none'", Worker, "https://cdn.test/w.js", false),
    ("6.8.3 child-src for workers", "script-src 'none'; child-src https:", Worker, "https://cdn.test/w.js", true),
    ("6.8.3 script-src before default-src", "default-src *; script-src 'none'", Worker, "https://cdn.test/w.js", false),
    ("6.8.3 script-src for workers", "default-src 'none'; script-src https://cdn.test", Worker, "https://cdn.test/w.js", true),
    ("6.8.3 default-src for workers", "default-src 'self'", Worker, "https://cdn.test/w.js", false),
    ("6.8.3 default-src for workers, the same origin", "default-src 'self'", Worker, "https://example.com/w.js", true),
    ("6.8.3 script-src-elem is not for workers", "script-src-elem 'none'; script-src 'self'", Worker, "https://example.com/w.js", true),
    ("6.8.3 frame-src is not for workers", "frame-src 'none'", Worker, "https://cdn.test/w.js", true),
    ("6.8.3 worker-src is not for scripts", "worker-src 'none'", Script, "https://cdn.test/a.js", true),
    ("6.8.3 worker-src is not for frames", "worker-src 'none'", Frame, "https://cdn.test/", true),
    ("6.7.1.1 stricter: under 'strict-dynamic' no worker, as HTML gives it no nonce (CSP3 allows it: never parser-inserted)", "script-src 'nonce-abc' 'strict-dynamic' https:", Worker, "https://cdn.test/w.js", false),
    ("6.7.1.1 stricter: under 'strict-dynamic' not the page's own worker either", "script-src 'nonce-abc' 'strict-dynamic' https: 'self'", Worker, "https://example.com/w.js", false),
    // object-src, media-src, font-src and manifest-src, then default-src.
    ("6.8.3 object-src", "default-src *; object-src 'none'", Object, "https://cdn.test/a.swf", false),
    ("6.8.3 object-src before default-src", "default-src 'none'; object-src https:", Object, "https://cdn.test/a.swf", true),
    ("6.8.3 default-src for objects", "default-src 'none'", Object, "https://cdn.test/a.swf", false),
    ("6.8.3 nothing else for objects", "script-src 'none'; child-src 'none'; frame-src 'none'", Object, "https://cdn.test/a.swf", true),
    ("6.8.3 media-src", "default-src *; media-src 'none'", Media, "https://cdn.test/a.mp4", false),
    ("6.8.3 media-src before default-src", "default-src 'none'; media-src https:", Media, "https://cdn.test/a.mp4", true),
    ("6.8.3 default-src for media", "default-src 'none'", Media, "https://cdn.test/a.mp4", false),
    ("6.8.3 nothing else for media", "img-src 'none'; object-src 'none'", Media, "https://cdn.test/a.mp4", true),
    ("6.8.3 font-src", "default-src *; font-src 'none'", Font, "https://cdn.test/a.woff2", false),
    ("6.8.3 font-src before default-src", "default-src 'none'; font-src https:", Font, "https://cdn.test/a.woff2", true),
    ("6.8.3 default-src for fonts", "default-src 'none'", Font, "https://cdn.test/a.woff2", false),
    ("6.8.3 nothing else for fonts", "style-src 'none'; style-src-elem 'none'", Font, "https://cdn.test/a.woff2", true),
    ("6.8.3 manifest-src", "default-src *; manifest-src 'none'", Manifest, "https://cdn.test/m.json", false),
    ("6.8.3 manifest-src before default-src", "default-src 'none'; manifest-src 'self'", Manifest, "https://example.com/m.json", true),
    ("6.8.3 default-src for manifests", "default-src 'none'", Manifest, "https://example.com/m.json", false),
    ("6.8.3 nothing else for manifests", "connect-src 'none'; img-src 'none'", Manifest, "https://cdn.test/m.json", true),
    ("6.8.3 the new directives are not for images", "object-src 'none'; media-src 'none'; font-src 'none'; manifest-src 'none'; worker-src 'none'", Image, "https://cdn.test/a.png", true),
];

#[test]
fn workers_objects_media_fonts_and_manifests() {
    run("https://example.com/page", MORE_KINDS);
}

#[test]
fn workers_are_script_like() {
    // 6.7.1.1: a worker's destination is script-like, so its nonce counts.
    let evil = u("https://evil.test/w.js");
    let mut l = PolicyList::new(&u("https://example.com/"));
    l.add_header("worker-src 'nonce-abc' https://cdn.test")
        .unwrap();
    assert!(l.check(Worker, &evil, "abc").allowed);
    assert!(!l.check(Worker, &evil, "").allowed);
    assert!(l.check(Worker, &u("https://cdn.test/w.js"), "").allowed);
    // Stricter, as for scripts: under 'strict-dynamic' a nonce only, from
    // whichever directive governs.
    for p in [
        "worker-src 'strict-dynamic' 'nonce-abc' https://cdn.test",
        "script-src 'strict-dynamic' 'nonce-abc' https://cdn.test",
        "default-src 'strict-dynamic' 'nonce-abc' https://cdn.test",
    ] {
        let mut l = PolicyList::new(&u("https://example.com/"));
        l.add_header(p).unwrap();
        assert!(
            !l.check(Worker, &u("https://cdn.test/w.js"), "").allowed,
            "{p}"
        );
        assert!(l.check(Worker, &evil, "abc").allowed, "{p}");
    }
    // 6.1.6 nonces are for script-like and style requests only.
    let mut l = PolicyList::new(&u("https://example.com/"));
    l.add_header("default-src 'nonce-abc'").unwrap();
    for k in [Object, Media, Font, Manifest, Image, Connect, Frame] {
        assert!(!l.check(k, &evil, "abc").allowed, "{k:?}");
    }
}

#[rustfmt::skip]
const FROM_HTTP: &[Row] = &[
    ("6.7.2.7 'self': http page, https on the same host", "img-src 'self'", Image, "https://example.com/", true),
    ("6.7.2.7 'self': http page, ws on the same host", "connect-src 'self'", Connect, "ws://example.com/", true),
    ("6.7.2.7 'self': http page, wss on the same host", "connect-src 'self'", Connect, "wss://example.com/", true),
    ("6.7.2.7 'self': the default ports only", "img-src 'self'", Image, "https://example.com:8080/", false),
    ("6.7.2.7 'self': not https on http's default port", "img-src 'self'", Image, "https://example.com:80/", false),
    ("6.7.2.7 schemeless host-source: http page, upgraded", "img-src cdn.test", Image, "https://cdn.test/", true),
    ("6.7.2.7 schemeless host-source: http page, http", "img-src cdn.test", Image, "http://cdn.test/", true),
];

#[test]
fn self_and_schemeless_sources_upgrade_from_an_http_page() {
    run("http://example.com/", FROM_HTTP);
    // The same non-default port on both sides is the same port.
    run(
        "http://example.com:8080/",
        &[(
            "6.7.2.7 'self': the same port, upgraded",
            "img-src 'self'",
            Image,
            "https://example.com:8080/",
            true,
        )],
    );
}

#[test]
fn star_matches_the_pages_own_scheme() {
    run(
        "ftp://files.test/",
        &[
            (
                "6.7.2.7 * : the page's scheme",
                "img-src *",
                Image,
                "ftp://other.test/x",
                true,
            ),
            (
                "6.7.2.7 * : and HTTP(S)",
                "img-src *",
                Image,
                "https://other.test/x",
                true,
            ),
        ],
    );
    // An opaque page has no scheme of its own, and no 'self'.
    run(
        "data:text/html,x",
        &[
            (
                "6.7.2.7 * : opaque page",
                "img-src *",
                Image,
                "data:image/png,x",
                false,
            ),
            (
                "6.7.2.7 'self': opaque page",
                "img-src 'self'",
                Image,
                "https://example.com/",
                false,
            ),
            (
                "6.7.2.7 schemeless: opaque page",
                "img-src cdn.test",
                Image,
                "https://cdn.test/",
                false,
            ),
            (
                "6.7.2.7 with a scheme: opaque page",
                "img-src https://cdn.test",
                Image,
                "https://cdn.test/",
                true,
            ),
        ],
    );
}

const HELLO: &str = "alert('Hello, world.');";
const HELLO_SHA256: &str = "qznLcsROx4GACP2dm0UCKCzCG+HiZ1guq6ZZDob/Tng=";

type InlineRow = (
    &'static str,
    &'static str,
    Inline,
    &'static str,
    &'static str,
    bool,
);

#[rustfmt::skip]
const INLINE: &[InlineRow] = &[
    // 6.7.3.2 Does a source list allow all inline behavior for type.
    ("6.7.3.2 'unsafe-inline'", "script-src 'unsafe-inline'", Inline::Script, "", "x()", true),
    ("6.7.3.2 a nonce turns 'unsafe-inline' off", "script-src 'unsafe-inline' 'nonce-abc'", Inline::Script, "", "x()", false),
    ("6.7.3.2 a hash turns 'unsafe-inline' off", "style-src 'unsafe-inline' 'sha256-AAAA'", Inline::Style, "", "p{}", false),
    ("6.7.3.2 'strict-dynamic' turns it off for scripts", "script-src 'unsafe-inline' 'strict-dynamic'", Inline::Script, "", "x()", false),
    ("6.7.3.2 'strict-dynamic' turns it off for handlers", "script-src 'unsafe-inline' 'strict-dynamic'", Inline::ScriptAttr, "", "x()", false),
    ("6.7.3.2 'strict-dynamic' turns it off for javascript:", "script-src 'unsafe-inline' 'strict-dynamic'", Inline::JavascriptUrl, "", "x()", false),
    ("6.7.3.2 'strict-dynamic' is not for styles", "style-src 'unsafe-inline' 'strict-dynamic'", Inline::Style, "", "p{}", true),
    ("6.7.3.2 'unsafe-inline' allows javascript:", "script-src 'unsafe-inline'", Inline::JavascriptUrl, "", "x()", true),
    ("6.7.3.2 a URL source does not", "script-src *", Inline::JavascriptUrl, "", "x()", false),
    ("6.7.3.2 'self' does not", "default-src 'self'", Inline::Style, "", "p{}", false),
    // 6.7.3.3 Does element match source list: nonces.
    ("6.7.3.3 the nonce", "script-src 'unsafe-inline' 'nonce-abc'", Inline::Script, "abc", "x()", true),
    ("6.7.3.3 a nonce is case-sensitive", "script-src 'nonce-abc'", Inline::Script, "ABC", "x()", false),
    ("6.7.3.3 the keyword is any case", "script-src 'NONCE-abc'", Inline::Script, "abc", "x()", true),
    ("6.7.3.3 nonces are for elements, not handlers", "script-src 'nonce-abc'", Inline::ScriptAttr, "abc", "x()", false),
    ("6.7.3.3 a nonce on a style", "style-src 'nonce-abc'", Inline::Style, "abc", "p{}", true),
    // 6.7.3.3: hashes, base64 of the digest of the text.
    ("6.7.3.3 sha256 (the standard's example)", "script-src 'sha256-qznLcsROx4GACP2dm0UCKCzCG+HiZ1guq6ZZDob/Tng='", Inline::Script, "", HELLO, true),
    ("6.7.3.3 sha256, another text", "script-src 'sha256-qznLcsROx4GACP2dm0UCKCzCG+HiZ1guq6ZZDob/Tng='", Inline::Script, "", "alert(1)", false),
    ("6.7.3.3 url-safe base64 is read as base64", "script-src 'sha256-qznLcsROx4GACP2dm0UCKCzCG-HiZ1guq6ZZDob_Tng='", Inline::Script, "", HELLO, true),
    ("6.7.3.3 the algorithm in any case", "script-src 'SHA256-qznLcsROx4GACP2dm0UCKCzCG+HiZ1guq6ZZDob/Tng='", Inline::Script, "", HELLO, true),
    ("6.7.3.3 compared as written, padding too", "script-src 'sha256-qznLcsROx4GACP2dm0UCKCzCG+HiZ1guq6ZZDob/Tng'", Inline::Script, "", HELLO, false),
    ("6.7.3.3 sha384", "script-src 'sha384-HT2E9NfWiuQ/w1PRai+hTyqW16NIoCGA/m8VQDUopfAtcz6YQjtsMmQd5uRbVDpW'", Inline::Script, "", "alert(1)", true),
    ("6.7.3.3 sha512", "script-src 'sha512-+uuYUxxe7oWIShQrWEmMn/fixz/rxDP4qcAZddXLDM3nN8/tpk1ZC2jXQk6N+mXE65jwfzNVUJL/qjA3y9KbuQ=='", Inline::Script, "", "alert(1)", true),
    ("6.7.3.3 UTF-8 text", "style-src 'sha256-SplVfkAzw1Od4utlRyAXytX5VX96BiWgnxw/biumnEw='", Inline::Style, "", "é", true),
    ("6.7.3.3 hashes need 'unsafe-hashes' for handlers (unsupported)", "script-src 'sha256-bhHHL3z2vDgxUt0W3dWQOrprscmda2Y5pLsLg4GF+pI='", Inline::ScriptAttr, "", "alert(1)", false),
    ("6.7.3.3 a hash beside 'strict-dynamic'", "script-src 'strict-dynamic' 'sha256-bhHHL3z2vDgxUt0W3dWQOrprscmda2Y5pLsLg4GF+pI='", Inline::Script, "", "alert(1)", true),
    // 6.8.2 the effective directive for inline checks, and its fallback.
    ("6.8.2 no script directive, no restriction", "img-src 'none'", Inline::Script, "", "x()", true),
    ("6.8.2 script-src-attr for handlers", "script-src-attr 'unsafe-inline'; script-src 'none'", Inline::ScriptAttr, "", "x()", true),
    ("6.8.2 script-src-attr is not for elements", "script-src-attr 'unsafe-inline'; script-src 'none'", Inline::Script, "", "x()", false),
    ("6.8.2 style-src-attr for the style attribute", "style-src-attr 'none'; style-src 'unsafe-inline'", Inline::StyleAttr, "", "c:red", false),
    ("6.8.2 style-src for the element", "style-src-attr 'none'; style-src 'unsafe-inline'", Inline::Style, "", "p{}", true),
    ("6.8.2 default-src for both", "default-src 'unsafe-inline'", Inline::StyleAttr, "", "c:red", true),
    ("6.8.2 javascript: through script-src-elem", "script-src-elem 'unsafe-inline'; script-src-attr 'none'", Inline::JavascriptUrl, "", "x()", true),
    ("6.8.2 javascript: not through script-src-attr", "script-src-elem 'none'; script-src-attr 'unsafe-inline'", Inline::JavascriptUrl, "", "x()", false),
];

#[test]
fn inline_script_and_style() {
    assert_eq!(HELLO_SHA256.len(), 44);
    for &(sec, policy, kind, nonce, text, want) in INLINE {
        let mut l = PolicyList::new(&u("https://example.com/"));
        l.add_header(policy).unwrap();
        let v = l.check_inline(kind, nonce, text);
        assert_eq!(
            v.allowed, want,
            "{sec}: `{policy}` {kind:?} {nonce:?} {text:?}"
        );
    }
}

#[test]
fn script_fetches_nonces_and_strict_dynamic() {
    // 6.7.1.1 Script directives pre-request check, 6.7.2.2 Does nonce match.
    let mut l = PolicyList::new(&u("https://example.com/"));
    l.add_header("script-src 'nonce-abc' https://cdn.test; img-src 'nonce-abc'")
        .unwrap();
    let evil = u("https://evil.test/a.js");
    assert!(l.check(Script, &evil, "abc").allowed, "6.7.2.2 the nonce");
    assert!(!l.check(Script, &evil, "ab").allowed, "6.7.2.2 exactly");
    assert!(!l.check(Script, &evil, "").allowed, "6.7.2.2 empty is none");
    assert!(l.check(Script, &u("https://cdn.test/a.js"), "").allowed);
    assert!(
        !l.check(Image, &evil, "abc").allowed,
        "6.1.6 nonces are for scripts and styles"
    );
    // 6.7.1.1 step 6: under 'strict-dynamic' the URL sources are not read.
    // (Stricter: a script a script inserts is the caller's to allow.)
    let mut l = PolicyList::new(&u("https://example.com/"));
    l.add_header("script-src 'strict-dynamic' 'nonce-abc' https://cdn.test 'self'; style-src 'strict-dynamic' https://cdn.test")
        .unwrap();
    assert!(!l.check(Script, &u("https://cdn.test/a.js"), "").allowed);
    assert!(!l.check(Script, &u("https://example.com/a.js"), "").allowed);
    assert!(l.check(Script, &evil, "abc").allowed);
    assert!(l.check(Style, &u("https://cdn.test/a.css"), "").allowed);
    let p = &l.policies()[0];
    let s = p.directive(kaicsp::Directive::ScriptSrc).unwrap();
    assert!(s.strict_dynamic() && s.has_nonce_or_hash() && !s.unsafe_inline());
    assert_eq!(s.len(), 3);
}

#[test]
fn frame_ancestors() {
    // 6.4.2 frame-ancestors: every ancestor's origin must match.
    let mut l = PolicyList::new(&u("https://example.com/"));
    l.add_header("frame-ancestors 'self' https://partner.test; default-src 'none'")
        .unwrap();
    let me = u("https://example.com");
    let partner = u("https://partner.test");
    let evil = u("https://evil.test");
    assert!(l.check_ancestors(&[]).allowed, "a top-level document");
    assert!(l.check_ancestors(&[me]).allowed);
    assert!(l.check_ancestors(&[partner, me]).allowed);
    assert!(!l.check_ancestors(&[evil]).allowed);
    assert!(!l.check_ancestors(&[me, evil]).allowed, "every ancestor");
    assert!(
        !l.check_ancestors(&[Url::new("", "", "", "")]).allowed,
        "an opaque ancestor"
    );
    let mut none = PolicyList::new(&u("https://example.com/"));
    none.add_header("frame-ancestors 'none'").unwrap();
    assert!(none.check_ancestors(&[]).allowed);
    assert!(!none.check_ancestors(&[me]).allowed);
    // No fallback to default-src.
    let mut d = PolicyList::new(&u("https://example.com/"));
    d.add_header("default-src 'none'").unwrap();
    assert!(d.check_ancestors(&[evil]).allowed);
}

#[test]
fn meta_policies() {
    // 3.3 The <meta> element: one policy, enforced, frame-ancestors dropped.
    let mut l = PolicyList::new(&u("https://example.com/"));
    l.add_meta("img-src 'self'; frame-ancestors 'none'")
        .unwrap();
    assert!(!l.check(Image, &u("https://cdn.test/"), "").allowed);
    assert!(l.check_ancestors(&[u("https://evil.test")]).allowed);
    assert_eq!(
        l.policies()[0].directive(kaicsp::Directive::FrameAncestors),
        None
    );
    // A meta holding only frame-ancestors adds nothing.
    let mut l = PolicyList::new(&u("https://example.com/"));
    l.add_meta("frame-ancestors 'none'").unwrap();
    assert!(l.policies().is_empty());
    // Header and meta policies combine: each must allow.
    let mut l = PolicyList::new(&u("https://example.com/"));
    l.add_header("img-src https:").unwrap();
    l.add_meta("img-src https://cdn.test").unwrap();
    assert!(l.check(Image, &u("https://cdn.test/a"), "").allowed);
    assert!(!l.check(Image, &u("https://other.test/a"), "").allowed);
}

#[test]
fn report_only_is_never_enforced() {
    // 3.2 Content-Security-Policy-Report-Only.
    let mut l = PolicyList::new(&u("https://example.com/"));
    l.add_report_only_header(
        "img-src 'none'; frame-ancestors 'none'; upgrade-insecure-requests; script-src 'none'",
    )
    .unwrap();
    let v = l.check(Image, &u("https://cdn.test/"), "");
    assert!(v.allowed && v.report_only_blocked);
    let v = l.check_inline(Inline::Script, "", "x()");
    assert!(v.allowed && v.report_only_blocked);
    let v = l.check_ancestors(&[u("https://evil.test")]);
    assert!(v.allowed && v.report_only_blocked);
    assert!(!l.upgrade_insecure_requests());
    let v = l.check(Connect, &u("https://cdn.test/"), "");
    assert!(v.allowed && !v.report_only_blocked);
    // Beside an enforced policy, each says its own.
    l.add_header("img-src 'none'").unwrap();
    let v = l.check(Image, &u("https://cdn.test/"), "");
    assert!(!v.allowed && v.report_only_blocked);
}

#[test]
fn upgrade_insecure_requests() {
    // Upgrade Insecure Requests 4.1 (http to https, ws to wss), before the
    // CSP check as Fetch runs them.
    let mut l = PolicyList::new(&u("https://example.com/"));
    assert_eq!(l.upgrade(u("http://cdn.test/a")), u("http://cdn.test/a"));
    l.add_header("img-src https:; upgrade-insecure-requests")
        .unwrap();
    assert!(l.upgrade_insecure_requests());
    let cases = [
        ("http://cdn.test/a", "https://cdn.test/a"),
        ("HTTP://cdn.test:80/a", "https://cdn.test/a"),
        ("http://cdn.test:080/a", "https://cdn.test/a"),
        ("http://cdn.test:8080/a", "https://cdn.test:8080/a"),
        ("ws://chat.test/", "wss://chat.test/"),
        ("https://cdn.test/a", "https://cdn.test/a"),
        ("data:image/png,x", "data:image/png,x"),
        ("ftp://f.test/", "ftp://f.test/"),
    ];
    for (from, to) in cases {
        assert_eq!(l.upgrade(u(from)), u(to), "{from}");
    }
    assert!(!l.check(Image, &u("http://cdn.test/a"), "").allowed);
    assert!(
        l.check(Image, &l.upgrade(u("http://cdn.test/a")), "")
            .allowed
    );
}
