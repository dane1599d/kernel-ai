//! W3C Referrer Policy: the header, and the Referer each policy allows.
use webnet::Headers;
use webnet::referrer::{MAX_REFERER, Policy, from_headers, parse, referer};

use Policy::*;

const ALL: [(&str, Policy); 8] = [
    ("no-referrer", NoReferrer),
    ("no-referrer-when-downgrade", NoReferrerWhenDowngrade),
    ("same-origin", SameOrigin),
    ("origin", Origin),
    ("strict-origin", StrictOrigin),
    ("origin-when-cross-origin", OriginWhenCrossOrigin),
    (
        "strict-origin-when-cross-origin",
        StrictOriginWhenCrossOrigin,
    ),
    ("unsafe-url", UnsafeUrl),
];

#[test]
fn each_token_names_its_policy_in_any_case() {
    for (name, policy) in ALL {
        assert_eq!(parse(name), Some(policy));
        assert_eq!(parse(&name.to_ascii_uppercase()), Some(policy));
        assert_eq!(parse(&format!("  \t{name}\t ")), Some(policy));
    }
}

#[test]
fn the_last_known_policy_wins_and_the_rest_are_ignored() {
    // The spec's own example: a fallback for browsers that do not know the second.
    assert_eq!(parse("no-referrer, strict-origin"), Some(StrictOrigin));
    assert_eq!(parse("unsafe-url, made-up-policy"), Some(UnsafeUrl));
    assert_eq!(parse("made-up-policy, origin, , unknown"), Some(Origin));
    assert_eq!(parse("origin,same-origin,no-referrer"), Some(NoReferrer));
    assert_eq!(parse("ORIGIN , Same-Origin"), Some(SameOrigin));
}

#[test]
fn nothing_that_names_a_policy_sets_none() {
    for v in [
        "",
        " ",
        ",",
        ",,,",
        "unknown",
        "no referrer",
        "origin;same-origin",
        "\"origin\"",
        "origin origin",
        "never",
        "no-referrer\u{0}",
        "ｏｒｉｇｉｎ",
        "orıgin",
    ] {
        assert_eq!(parse(v), None, "{v:?}");
    }
}

#[test]
fn a_huge_list_is_read_in_one_pass() {
    let mut v = "x,".repeat(500_000);
    assert_eq!(parse(&v), None);
    v.push_str("origin");
    assert_eq!(parse(&v), Some(Origin));
    v.push_str(&" ,".repeat(500_000));
    assert_eq!(parse(&v), Some(Origin));
    assert_eq!(parse(&" ".repeat(1_000_000)), None);
}

#[test]
fn several_headers_are_one_list() {
    let mut h = Headers::new();
    assert_eq!(from_headers(&h), None);
    h.push("Referrer-Policy", "no-referrer").unwrap();
    h.push("referrer-policy", "same-origin, nonsense").unwrap();
    assert_eq!(from_headers(&h), Some(SameOrigin));
    h.push("REFERRER-POLICY", "bogus").unwrap();
    assert_eq!(from_headers(&h), Some(SameOrigin));
}

#[test]
fn the_default_is_strict_origin_when_cross_origin() {
    assert_eq!(Policy::default(), StrictOriginWhenCrossOrigin);
}

// The policy-by-scenario table. Scenarios, in order: same-origin, cross-origin
// (https), downgrade (https to http), upgrade (http to https), cross-origin
// (http to http).
const SCENARIOS: [(&str, &str); 5] = [
    ("https://a.example/p?q#f", "https://a.example/x"),
    ("https://a.example/p?q#f", "https://b.example/x"),
    ("https://a.example/p?q#f", "http://b.example/x"),
    ("http://a.example/p?q#f", "https://b.example/x"),
    ("http://a.example/p?q#f", "http://b.example/x"),
];
const FS: &str = "https://a.example/p?q";
const OS: &str = "https://a.example/";
const FH: &str = "http://a.example/p?q";
const OH: &str = "http://a.example/";

type Row = (Policy, [Option<&'static str>; 5]);

fn table() -> [Row; 8] {
    [
        (NoReferrer, [None; 5]),
        (
            NoReferrerWhenDowngrade,
            [Some(FS), Some(FS), None, Some(FH), Some(FH)],
        ),
        (SameOrigin, [Some(FS), None, None, None, None]),
        (Origin, [Some(OS), Some(OS), Some(OS), Some(OH), Some(OH)]),
        (StrictOrigin, [Some(OS), Some(OS), None, Some(OH), Some(OH)]),
        (
            OriginWhenCrossOrigin,
            [Some(FS), Some(OS), Some(OS), Some(OH), Some(OH)],
        ),
        (
            StrictOriginWhenCrossOrigin,
            [Some(FS), Some(OS), None, Some(OH), Some(OH)],
        ),
        (
            UnsafeUrl,
            [Some(FS), Some(FS), Some(FS), Some(FH), Some(FH)],
        ),
    ]
}

#[test]
fn each_policy_in_each_scenario() {
    for (policy, want) in table() {
        for (i, (src, dst)) in SCENARIOS.iter().enumerate() {
            assert_eq!(
                referer(policy, src, dst).as_deref(),
                want[i],
                "{policy:?} {src} -> {dst}"
            );
        }
    }
}

#[test]
fn a_different_port_or_scheme_is_cross_origin() {
    let src = "https://a.example/p";
    assert_eq!(referer(SameOrigin, src, "https://a.example:8443/x"), None);
    assert_eq!(
        referer(SameOrigin, src, "https://a.example:443/x").as_deref(),
        Some(src)
    );
    assert_eq!(referer(SameOrigin, src, "wss://a.example/x"), None);
    assert_eq!(
        referer(OriginWhenCrossOrigin, src, "https://sub.a.example/").as_deref(),
        Some("https://a.example/")
    );
}

#[test]
fn credentials_and_fragments_never_go() {
    let src = "https://user:pa55@a.example:8443/dir/p?x=1&y=2#frag";
    for dst in ["https://a.example:8443/z", "https://b.example/"] {
        for (_, policy) in ALL {
            if let Some(r) = referer(policy, src, dst) {
                assert!(!r.contains("user") && !r.contains("pa55"), "{r}");
                assert!(!r.contains('@') && !r.contains('#'), "{r}");
            }
        }
    }
    assert_eq!(
        referer(UnsafeUrl, src, "https://b.example/").as_deref(),
        Some("https://a.example:8443/dir/p?x=1&y=2")
    );
    assert_eq!(
        referer(Origin, src, "https://b.example/").as_deref(),
        Some("https://a.example:8443/")
    );
}

#[test]
fn the_url_is_written_the_way_the_url_standard_does() {
    let r = |s: &str| referer(UnsafeUrl, s, "https://b.example/");
    assert_eq!(
        r("HTTPS://A.Example:443").as_deref(),
        Some("https://a.example/")
    );
    assert_eq!(
        r("https://a.example?q=1").as_deref(),
        Some("https://a.example/?q=1")
    );
    assert_eq!(
        r("https://a.example/p?").as_deref(),
        Some("https://a.example/p?")
    );
    assert_eq!(
        r("https://a.example/#").as_deref(),
        Some("https://a.example/")
    );
    assert_eq!(
        r("https://@a.example/").as_deref(),
        Some("https://a.example/")
    );
}

#[test]
fn opaque_and_local_sources_send_nothing() {
    for src in [
        "data:text/html,hi",
        "about:blank",
        "about:srcdoc",
        "blob:https://a.example/uuid",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "",
        "not a url",
        "/relative",
        "https:///nohost",
    ] {
        for (_, policy) in ALL {
            assert_eq!(referer(policy, src, "https://b.example/"), None, "{src}");
            assert_eq!(referer(policy, src, "http://b.example/"), None, "{src}");
        }
    }
}

#[test]
fn a_target_with_no_network_origin_gets_nothing() {
    for dst in ["data:,x", "about:blank", "", "garbage", "file:///x"] {
        for (_, policy) in ALL {
            assert_eq!(referer(policy, "https://a.example/", dst), None, "{dst}");
        }
    }
}

#[test]
fn loopback_counts_as_trustworthy_for_downgrade() {
    let from = |src, dst| referer(StrictOrigin, src, dst);
    assert_eq!(
        from("http://localhost/p", "http://a.example/"),
        None,
        "loopback to a plain http host is a downgrade"
    );
    assert_eq!(
        from("http://localhost/p", "http://127.0.0.1/").as_deref(),
        Some("http://localhost/")
    );
    assert_eq!(
        from("http://[::1]:8080/p", "https://a.example/").as_deref(),
        Some("http://[::1]:8080/")
    );
    assert_eq!(from("http://app.localhost/p", "http://a.example/"), None);
    // Names that only look like loopback are not.
    assert_eq!(
        from("http://127.0.0.1.example/p", "http://a.example/").as_deref(),
        Some("http://127.0.0.1.example/")
    );
    assert_eq!(
        from("http://localhost.example/p", "http://a.example/").as_deref(),
        Some("http://localhost.example/")
    );
    assert_eq!(
        from("https://a.example/p", "http://localhost/").as_deref(),
        Some("https://a.example/")
    );
    assert_eq!(
        from("https://a.example/p", "http://127.0.0.2/").as_deref(),
        Some("https://a.example/")
    );
    assert_eq!(from("https://a.example/p", "http://128.0.0.1/"), None);
}

#[test]
fn a_long_url_is_cut_to_its_origin() {
    let path = "a".repeat(MAX_REFERER - "https://a.example/".len());
    let exact = format!("https://a.example/{path}");
    assert_eq!(exact.len(), MAX_REFERER);
    assert_eq!(
        referer(UnsafeUrl, &exact, "https://b.example/").as_deref(),
        Some(exact.as_str())
    );
    let longer = format!("{exact}b");
    assert_eq!(
        referer(UnsafeUrl, &longer, "https://b.example/").as_deref(),
        Some("https://a.example/")
    );
    // A URL too long for the URL reader sends nothing at all.
    let huge = format!("https://a.example/{}", "a".repeat(100_000));
    assert_eq!(referer(UnsafeUrl, &huge, "https://b.example/"), None);
}

#[test]
fn no_input_panics() {
    let mut x = 0x9e37_79b9_7f4a_7c15_u64;
    let parts = [
        "https",
        "http",
        "data",
        ":",
        "//",
        "@",
        "#",
        "?",
        "/",
        "[",
        "]",
        "::1",
        "a.example",
        "localhost",
        ":99999",
        ":80",
        " ",
        "\u{0}",
        "é",
        "%",
        "\\",
        "user:pw",
    ];
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for _ in 0..20_000 {
        let mut s = [String::new(), String::new()];
        for t in &mut s {
            for _ in 0..(next() % 8) {
                t.push_str(parts[(next() % parts.len() as u64) as usize]);
            }
        }
        let _ = parse(&s[0]);
        for (_, p) in ALL {
            if let Some(r) = referer(p, &s[0], &s[1]) {
                assert!(!r.contains('#') && !r.contains('@'), "{r}");
                assert!(r.len() <= MAX_REFERER);
            }
        }
    }
}
