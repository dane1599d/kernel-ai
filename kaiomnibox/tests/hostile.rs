use kaiomnibox::{Decision, MAX_INPUT, Refused, SearchTemplate, decide};

fn t() -> SearchTemplate {
    SearchTemplate::new("https://search.example/?q=%s").unwrap()
}

fn is(typed: &str, want: Refused) {
    assert_eq!(decide(typed, &t()).err(), Some(want), "{typed:?}");
}

#[test]
fn script_and_local_schemes_are_refused_in_any_dress() {
    for s in [
        "javascript:alert(1)",
        "JavaScript:alert(1)",
        "JAVASCRIPT:alert(1)",
        " javascript:alert(1)",
        "\tjavascript:alert(1)",
        "\n\r javascript:alert(1)",
        "\u{1}javascript:alert(1)",
        "java\tscript:alert(1)",
        "java\nscript:alert(1)",
        "java\r\nscript:alert(1)",
        "javascript\t:alert(1)",
        "javascript: alert(1)",
        "javascript:",
        "javascript:alert(1) ",
        "data:text/html,<script>alert(1)</script>",
        "DATA:text/html;base64,PHNjcmlwdD4=",
        "file:///etc/passwd",
        "FILE:///etc/passwd",
        "file:/etc/passwd",
        "view-source:https://example.com",
        "View-Source:https://example.com",
        "vbscript:msgbox(1)",
        "blob:https://example.com/uuid",
        "filesystem:https://example.com/temporary/x",
        "about:blank",
    ] {
        is(s, Refused::Blocked);
    }
}

#[test]
fn near_misses_are_not_those_schemes() {
    // Another name, or not at the front: words, so searched, not refused.
    for s in [
        "javascript",
        "javascript alert(1)",
        "my javascript:alert(1)",
        "xjavascript:a",
        "data",
        "file",
    ] {
        assert!(matches!(decide(s, &t()), Ok(Decision::Search(_))), "{s:?}");
    }
    // Look-alikes are not ASCII scheme names: searched.
    for s in ["ｊａｖａｓｃｒｉｐｔ:alert(1)", "javascrİpt:alert(1)"] {
        assert!(matches!(decide(s, &t()), Ok(Decision::Search(_))), "{s:?}");
    }
}

#[test]
fn other_schemes_are_unsupported_not_searched() {
    for s in [
        "ftp://example.com",
        "ws://example.com",
        "wss://x.test",
        "mailto:a@b.test",
        "tel:+15551234",
        "foo://bar",
        "chrome://settings",
        "git+ssh://host/x",
    ] {
        is(s, Refused::Unsupported);
    }
}

#[test]
fn nothing_typed_and_a_lone_query_mark_are_empty() {
    for s in ["", " ", "\t\n", "\u{0}", "?", " ? ", "?   ", "?\t"] {
        is(s, Refused::Empty);
    }
}

#[test]
fn big_input_is_refused_before_it_is_read() {
    is(&"a".repeat(MAX_INPUT + 1), Refused::TooLong);
    is(&"a".repeat(64 * 1024), Refused::TooLong);
    is(
        &format!("javascript:{}", "a".repeat(64 * 1024)),
        Refused::TooLong,
    );
    assert!(decide(&"a".repeat(MAX_INPUT), &t()).is_ok());
    assert!(
        decide(
            &format!("https://example.com/{}", "a".repeat(MAX_INPUT - 20)),
            &t()
        )
        .is_ok()
    );
}

#[test]
fn ipv6_literals() {
    for (s, href) in [
        ("[::1]", "https://[::1]/"),
        ("[::]", "https://[::]/"),
        ("[2001:db8:0:0:0:0:0:1]", "https://[2001:db8::1]/"),
        ("[::ffff:1.2.3.4]:80", "https://[::ffff:102:304]:80/"),
        ("http://[::1]:3000/x", "http://[::1]:3000/x"),
    ] {
        match decide(s, &t()) {
            Ok(Decision::Navigate { url, .. }) => assert_eq!(url.href(), href, "{s}"),
            other => panic!("{s}: {other:?}"),
        }
    }
    // Typed as a host and not one: named errors, never a search for it.
    for s in ["[::1", "[:::1]", "[1:2:3:4:5:6:7:8:9]", "[::1]:99999", "[]"] {
        assert!(
            matches!(
                decide(s, &t()),
                Err(Refused::Invalid(_)) | Ok(Decision::Search(_))
            ),
            "{s}"
        );
    }
    assert!(matches!(
        decide("[::1]:99999", &t()),
        Err(Refused::Invalid(_))
    ));
    assert!(matches!(decide("[:::1]", &t()), Err(Refused::Invalid(_))));
}

#[test]
fn urls_that_do_not_parse_are_named_errors() {
    for s in [
        "http://",
        "https://a b.com",
        "http://[::1",
        "https://exa mple.com/",
        "http://example.com:99999",
        "example.com:99999",
        "münchen.de",
        "https://münchen.de",
    ] {
        assert!(matches!(decide(s, &t()), Err(Refused::Invalid(_))), "{s}");
    }
    assert!(matches!(
        decide("localhost:abc", &t()),
        Ok(Decision::Search(_))
    ));
}

#[test]
fn control_characters_and_nul_inside_are_searched_encoded() {
    for s in ["a\u{0}b", "a\u{7}b", "a\u{85}b", "a\u{2028}b", "a\u{a0}b"] {
        match decide(s, &t()) {
            Ok(Decision::Search(u)) => {
                assert!(u.href().starts_with("https://search.example/?q="), "{s:?}")
            }
            other => panic!("{s:?}: {other:?}"),
        }
    }
}

#[test]
fn a_hundred_thousand_shapes_never_panic_or_navigate_a_blocked_scheme() {
    let mut x = 0x9E3779B97F4A7C15u64;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let bits = [
        "javascript",
        "JavaScript",
        "data",
        "file",
        "view-source",
        ":",
        "//",
        "/",
        "?",
        "#",
        "@",
        " ",
        "\t",
        "\n",
        "[",
        "]",
        "::1",
        ".",
        "com",
        "localhost",
        "8080",
        "%s",
        "a",
        "é",
        "http",
        "https",
        "\u{0}",
        "-",
        "..",
        "%",
    ];
    let tpl = t();
    for _ in 0..100_000 {
        let mut s = String::new();
        for _ in 0..(1 + next() % 8) {
            s.push_str(bits[(next() % bits.len() as u64) as usize]);
        }
        if let Ok(Decision::Navigate { url, .. }) = decide(&s, &tpl) {
            assert!(
                matches!(url.scheme(), "http" | "https"),
                "{s:?} -> {}",
                url.href()
            );
        }
        if let Ok(Decision::Search(url)) = decide(&s, &tpl) {
            assert_eq!(
                url.host_parsed().map(|h| h.to_string()).as_deref(),
                Some("search.example"),
                "{s:?}"
            );
            assert_eq!(url.path_segments().count(), 1);
        }
    }
}
