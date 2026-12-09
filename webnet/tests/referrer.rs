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
// (http to http), same-origin (http to http), and a downgrade to the same host.
const SCENARIOS: [(&str, &str); 7] = [
    ("https://a.example/p?q#f", "https://a.example/x"),
    ("https://a.example/p?q#f", "https://b.example/x"),
    ("https://a.example/p?q#f", "http://b.example/x"),
    ("http://a.example/p?q#f", "https://b.example/x"),
    ("http://a.example/p?q#f", "http://b.example/x"),
    ("http://a.example/p?q#f", "http://a.example/x"),
    ("https://a.example/p?q#f", "http://a.example/x"),
];
const FS: &str = "https://a.example/p?q";
const OS: &str = "https://a.example/";
const FH: &str = "http://a.example/p?q";
const OH: &str = "http://a.example/";

type Row = (Policy, [Option<&'static str>; 7]);

fn table() -> [Row; 8] {
    [
        (NoReferrer, [None; 7]),
        (
            NoReferrerWhenDowngrade,
            [Some(FS), Some(FS), None, Some(FH), Some(FH), Some(FH), None],
        ),
        (
            SameOrigin,
            [Some(FS), None, None, None, None, Some(FH), None],
        ),
        (
            Origin,
            [
                Some(OS),
                Some(OS),
                Some(OS),
                Some(OH),
                Some(OH),
                Some(OH),
                Some(OS),
            ],
        ),
        (
            StrictOrigin,
            [Some(OS), Some(OS), None, Some(OH), Some(OH), Some(OH), None],
        ),
        (
            OriginWhenCrossOrigin,
            [
                Some(FS),
                Some(OS),
                Some(OS),
                Some(OH),
                Some(OH),
                Some(FH),
                Some(OS),
            ],
        ),
        (
            StrictOriginWhenCrossOrigin,
            [Some(FS), Some(OS), None, Some(OH), Some(OH), Some(FH), None],
        ),
        (
            UnsafeUrl,
            [
                Some(FS),
                Some(FS),
                Some(FS),
                Some(FH),
                Some(FH),
                Some(FH),
                Some(FS),
            ],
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
fn only_a_loopback_address_as_written_is_trusted() {
    let from = |src, dst| referer(StrictOrigin, src, dst);
    // Addresses: 127/8 and [::1] are trusted, so these are not downgrades.
    assert_eq!(
        from("http://127.0.0.1/p", "http://127.0.0.2/").as_deref(),
        Some("http://127.0.0.1/")
    );
    assert_eq!(
        from("http://[::1]:8080/p", "https://a.example/").as_deref(),
        Some("http://[::1]:8080/")
    );
    assert_eq!(
        from("https://a.example/p", "http://127.9.9.9/").as_deref(),
        Some("https://a.example/")
    );
    assert_eq!(
        from("https://a.example/p", "http://[::1]/").as_deref(),
        Some("https://a.example/")
    );
    // Names are not: webnet cannot know how a name resolves.
    for dst in [
        "http://localhost/",
        "http://evil.localhost/",
        "http://localhost./",
        "http://a.b.localhost:8080/x",
        "http://127.0.0.1./",
        "http://127.1/",
        "http://0x7f.0.0.1/",
        "http://2130706433/",
        "http://127.0.0.01/",
        "http://128.0.0.1/",
        "http://[::2]/",
        "http://[::ffff:127.0.0.1]/",
        "http://127.0.0.1.example/",
    ] {
        for (_, policy) in ALL {
            // Under no-referrer-when-downgrade and the strict ones, a downgrade
            // sends nothing at all; check the three that would leak the origin.
            if matches!(
                policy,
                NoReferrerWhenDowngrade | StrictOrigin | StrictOriginWhenCrossOrigin
            ) {
                assert_eq!(
                    referer(policy, "https://a.example/p?q", dst),
                    None,
                    "{policy:?} {dst}"
                );
            }
        }
    }
    // And a name as the source is not trusted either: http to http sends.
    for (src, origin) in [
        ("http://localhost/p", "http://localhost/"),
        ("http://evil.localhost/p", "http://evil.localhost/"),
        ("http://127.0.0.1./p", "http://127.0.0.1./"),
    ] {
        assert_eq!(
            from(src, "http://a.example/").as_deref(),
            Some(origin),
            "{src}"
        );
    }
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
fn a_tail_serialization_would_change_sends_the_origin_only() {
    let to = "https://b.example/";
    let o = Some("https://a.example/");
    let q = format!("https://a.example/?{}", "<".repeat(1400));
    assert_eq!(referer(UnsafeUrl, &q, to).as_deref(), o);
    let cjk = format!("https://a.example/?{}", "漢".repeat(500));
    assert_eq!(referer(UnsafeUrl, &cjk, to).as_deref(), o);
    for src in [
        "https://a.example/hidden/../x",
        "https://a.example/hidden/%2e%2E/x",
        "https://a.example/./x",
        "https://a.example/a/.",
        "https://a.example/a/%2e",
        "https://a.example/a/.%2E/",
        "https://a.example/{x}",
        "https://a.example/a`b",
        "https://a.example/a^b",
        "https://a.example/^",
        "https://a.example/a\"b",
        "https://a.example/é",
        "https://a.example/?q=\"",
        "https://a.example/?q='x'",
        "https://a.example/?q=>",
    ] {
        assert_eq!(referer(UnsafeUrl, src, to).as_deref(), o, "{src}");
        assert_eq!(
            referer(SameOrigin, src, "https://a.example/z").as_deref(),
            o,
            "{src}"
        );
    }
    // Written the way the URL standard writes it: sent whole.
    for src in [
        "https://a.example/a/b.c/..d/.e/...",
        "https://a.example/%2e%2e%2e/x",
        "https://a.example/a%20b?x=%3C&y={}|`",
        "https://a.example/a%5Eb?x=^",
        "https://a.example/a/b/?a=b&c=d/e?f",
        "https://a.example/?q=@&r=:",
        "https://a.example/p;x=1",
    ] {
        assert_eq!(referer(UnsafeUrl, src, to).as_deref(), Some(src), "{src}");
    }
}

#[test]
fn the_length_cut_is_after_the_fragment_is_dropped() {
    let path = "a".repeat(4090 - "https://a.example/".len());
    let src = format!("https://a.example/{path}#{}", "f".repeat(100));
    assert_eq!(
        referer(UnsafeUrl, &src, "https://b.example/").as_deref(),
        Some(&src[..4090])
    );
}

#[test]
fn a_quoted_comma_does_not_split() {
    assert_eq!(parse("no-referrer, \"a,unsafe-url,b\""), Some(NoReferrer));
    assert_eq!(parse("\"a\\\",unsafe-url\", origin"), Some(Origin));
    assert_eq!(parse("\"unclosed, unsafe-url"), None);
    assert_eq!(
        parse("same-origin, \"unclosed, unsafe-url"),
        Some(SameOrigin)
    );
}

/// Whole URLs, mutated in each part, through every policy: nothing panics, and
/// what is sent has no user name or fragment, keeps the source's origin, and
/// is a URL that reads back to that origin.
#[test]
fn mutated_urls_keep_their_shape() {
    let mut x = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let schemes = ["https", "http", "HTTPS", "wss", "ws", "data", "file", "ftp"];
    let userinfos = ["", "UIMARK@", "UIMARK:PWMARK@", "@", ":@"];
    let hosts = [
        "a.example",
        "A.Example",
        "[::1]",
        "127.0.0.1",
        "localhost",
        "b.example",
    ];
    let ports = ["", ":80", ":443", ":8443", ":", ":99999", ":x"];
    let paths = [
        "", "/", "/p", "/a/b/", "/..", "/a/../b", "/%2e", "/{x}", "/é", "/a b", "/a?", "/;=@",
    ];
    let queries = ["", "?", "?a=b", "?<", "?'", "?@", "?漢", "?\u{1}", "?a=b?c"];
    let frags = ["", "#", "#FRMARK", "#FRMARK?x=y"];
    let mut built = 0;
    for _ in 0..20_000 {
        let mut url = || {
            let mut pick = |l: &[&'static str]| l[(next() % l.len() as u64) as usize];
            format!(
                "{}://{}{}{}{}{}{}",
                pick(&schemes),
                pick(&userinfos),
                pick(&hosts),
                pick(&ports),
                pick(&paths),
                pick(&queries),
                pick(&frags)
            )
        };
        let (src, dst) = (url(), url());
        for (_, policy) in ALL {
            let Some(r) = referer(policy, &src, &dst) else {
                continue;
            };
            built += 1;
            let got = webnet::origin::parse_url(&r).expect("what is sent parses");
            let from = webnet::origin::parse_url(&src).unwrap();
            assert_eq!(got.origin, from.origin, "{src} -> {r}");
            assert!(!got.has_credentials, "{r}");
            assert!(!r.contains("UIMARK") && !r.contains("PWMARK"), "{r}");
            assert!(!r.contains("FRMARK") && !r.contains('#'), "{r}");
        }
    }
    assert!(built > 10_000, "only {built} values reached the checks");
}

#[test]
fn no_header_input_panics() {
    let mut x = 0x2545_f491_4f6c_dd1d_u64;
    let parts = [
        "origin",
        "no-referrer",
        ",",
        " ",
        "\"",
        "\\",
        "x",
        "\u{0}",
        "é",
        "ORIGIN",
        "\t",
    ];
    for _ in 0..20_000 {
        let mut v = String::new();
        for _ in 0..16 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            v.push_str(parts[(x % parts.len() as u64) as usize]);
        }
        let _ = parse(&v);
    }
}
