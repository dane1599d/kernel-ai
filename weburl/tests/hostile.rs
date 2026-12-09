//! Hostile input: CR, LF, tab and NUL in every component, very long inputs,
//! deep `../`, mixed IPv4 forms, and the userinfo and backslash tricks that
//! make parsers disagree.
mod common;
use common::{check, parse, url};
use weburl::{Error, Limits, Url};

#[test]
fn tab_cr_and_lf_are_removed_everywhere() {
    let u = url("ht\ttp://us\ner:pa\rss@ho\tst:8\n0/pa\rth?qu\ney#fr\tag");
    assert_eq!(u.href(), "http://user:pass@host/path?quey#frag");
    let u = url("sc\n:op\taque\r path");
    assert_eq!(u.href(), "sc:opaque path");
}

#[test]
fn leading_and_trailing_c0_and_space_are_trimmed_and_nothing_inside() {
    assert_eq!(url("\u{0}\u{1f} http://x/ \u{0}").href(), "http://x/");
    assert_eq!(url("http://x/a\u{0}b").href(), "http://x/a%00b");
}

#[test]
fn nul_in_each_component() {
    check(&[
        ("ht\u{0}tp://x/", "", None),
        ("http://u\u{0}:p\u{0}@x/", "", Some("http://u%00:p%00@x/")),
        ("http://x\u{0}y/", "", None),
        ("http://x%00y/", "", None),
        ("sc://x\u{0}y/", "", None),
        ("http://x:8\u{0}0/", "", None),
        ("http://x/a\u{0}b", "", Some("http://x/a%00b")),
        ("http://x/?a\u{0}b", "", Some("http://x/?a%00b")),
        ("http://x/#a\u{0}b", "", Some("http://x/#a%00b")),
        ("sc:a\u{0}b", "", Some("sc:a%00b")),
        ("http://[::1\u{0}]/", "", None),
    ]);
}

#[test]
fn other_controls_and_del() {
    check(&[
        ("http://x\u{1}y/", "", None),
        ("http://x\u{7f}y/", "", None),
        ("sc://x\u{1}y/", "", Some("sc://x%01y/")),
        ("http://x/\u{1}\u{7f}", "", Some("http://x/%01%7F")),
    ]);
}

#[test]
fn credentials_and_backslash_tricks() {
    check(&[
        (
            "http://evil.com\\@good.com/",
            "",
            Some("http://evil.com/@good.com/"),
        ),
        (
            "http://good.com@evil.com/",
            "",
            Some("http://good.com@evil.com/"),
        ),
        (
            "http://good.com:443@evil.com/",
            "",
            Some("http://good.com:443@evil.com/"),
        ),
        ("http://a:b@c:d@e/", "", Some("http://a:b%40c%3Ad@e/")),
        ("http://x/?@y", "", Some("http://x/?@y")),
        ("http://x#@y", "", Some("http://x/#@y")),
        ("http:\\\\x\\@y", "", Some("http://x/@y")),
        ("sc:\\\\x\\@y", "", Some("sc:\\\\x\\@y")),
        ("http://x%2fy/", "", None),
        ("http://x%5cy/", "", None),
        ("http://x%40y/", "", None),
        ("http://x%3ay/", "", None),
    ]);
}

#[test]
fn mixed_ipv4_forms() {
    check(&[
        ("http://0x7f.0.0.1", "", Some("http://127.0.0.1/")),
        ("http://0177.0.0.1", "", Some("http://127.0.0.1/")),
        ("http://127.1", "", Some("http://127.0.0.1/")),
        ("http://127.0.1", "", Some("http://127.0.0.1/")),
        ("http://0x7f000001", "", Some("http://127.0.0.1/")),
        ("http://0x7f.0x0.0x0.0x1", "", Some("http://127.0.0.1/")),
        ("http://127.000.000.001", "", Some("http://127.0.0.1/")),
        ("http://0177.1", "", Some("http://127.0.0.1/")),
        ("http://127.0.0.1.", "", Some("http://127.0.0.1/")),
        ("http://127.0.0.1..", "", Some("http://127.0.0.1../")),
        ("http://127%2e0%2e0%2e1", "", Some("http://127.0.0.1/")),
        ("http://0X7F.1", "", Some("http://127.0.0.1/")),
        ("http://1.2.3.256", "", None),
        ("http://1.2.65536", "", None),
        ("http://1.2.65535", "", Some("http://1.2.255.255/")),
        ("http://0x100.1", "", None),
        ("http://1.0x", "", Some("http://1.0.0.0/")),
        ("http://0.0.0.0x100", "", None),
        ("http://08.1", "", None),
        ("http://1.08", "", None),
        ("http://-1.2.3.4", "", None),
        ("http://1.2.3.-4.x", "", Some("http://1.2.3.-4.x/")),
    ]);
}

#[test]
fn overflowing_numbers_are_refused_without_wrapping() {
    let nines = format!("http://{}/", "9".repeat(100_000));
    assert_eq!(parse(&nines, ""), Err(Error::Ipv4OutOfRangePart));
    let hex = format!("http://0x{}/", "f".repeat(100_000));
    assert_eq!(parse(&hex, ""), Err(Error::Ipv4OutOfRangePart));
    // 2^32 + 1 would wrap to 0.0.0.1.
    assert_eq!(
        parse("http://4294967297/", ""),
        Err(Error::Ipv4OutOfRangePart)
    );
    assert_eq!(
        parse("http://1.4294967553", ""),
        Err(Error::Ipv4OutOfRangePart)
    );
    let zeros = format!("http://{}1/", "0".repeat(100_000));
    assert_eq!(url(&zeros).href(), "http://0.0.0.1/");
    let port = format!("http://x:{}80/", "0".repeat(100_000));
    assert_eq!(url(&port).href(), "http://x/");
    let big = format!("http://x:{}/", "9".repeat(100_000));
    assert_eq!(parse(&big, ""), Err(Error::PortOutOfRange));
    // 65536 + 80 would wrap to 80.
    assert_eq!(parse("http://x:65616/", ""), Err(Error::PortOutOfRange));
    // 2^32 + 80 would wrap a 32-bit count to 80.
    assert_eq!(
        parse("http://x:4294967376/", ""),
        Err(Error::PortOutOfRange)
    );
    let mut u = url("http://x/");
    assert!(u.set_port("4294967376").is_err());
    assert_eq!(u.href(), "http://x/");
}

#[test]
fn deep_dot_dot_stays_at_the_root() {
    let n = 200_000;
    assert_eq!(
        url(&format!("http://x/{}a", "../".repeat(n))).href(),
        "http://x/a"
    );
    assert_eq!(
        url(&format!("http://x/{}a", "%2e%2E/".repeat(n / 2))).href(),
        "http://x/a"
    );
    assert_eq!(
        url(&format!("http://x/{}", "..\\".repeat(n))).href(),
        "http://x/"
    );
    assert_eq!(
        url(&format!("file:///C:/{}", "../".repeat(n))).href(),
        "file:///C:/"
    );
    assert_eq!(url(&format!("sc:/{}", "../".repeat(n))).href(), "sc:/");
    let base = url("http://x/a/b/c");
    let r = Url::parse_with(&"../".repeat(n), Some(&base), &Limits::default()).unwrap();
    assert_eq!(r.href(), "http://x/");
    // A long first segment and many pops: each pop is O(1).
    let long = format!(
        "file:///{}/{}{}",
        "a".repeat(400_000),
        "b/".repeat(100_000),
        "../".repeat(100_000)
    );
    assert_eq!(url(&long).path_segments().count(), 2);
}

#[test]
fn input_past_the_cap_is_refused() {
    let limits = Limits { max_len: 64 };
    let at = format!("http://x/{}", "a".repeat(64 - 9));
    assert!(Url::parse_with(&at, None, &limits).is_ok());
    let past = format!("{at}a");
    assert_eq!(Url::parse_with(&past, None, &limits), Err(Error::TooLong));
    let huge = "a".repeat(Limits::default().max_len + 1);
    assert_eq!(Url::parse(&huge), Err(Error::TooLong));
    let mut u = url("http://x/");
    assert_eq!(u.set_pathname(&huge), Err(Error::TooLong));
    assert_eq!(u.href(), "http://x/");
}

#[test]
fn long_components_at_the_cap_parse() {
    let max = Limits::default().max_len;
    let label = format!("http://{}.com/", "a".repeat(max - 20));
    assert!(url(&label).hostname().starts_with("aaaa"));
    // An `xn--` label is decoded to be checked, and one past Punycode's cap
    // is refused, not decoded at length.
    let ace = format!("http://xn--{}.com/", "a".repeat(max - 20));
    assert_eq!(parse(&ace, ""), Err(Error::DomainToAscii));
    let path = format!("http://x/{}", "\u{e9}".repeat((max - 9) / 2));
    assert_eq!(url(&path).pathname().len(), 1 + 6 * ((max - 9) / 2));
    let at = format!("http://{}x/", "@".repeat(max - 9));
    assert!(url(&at).username().starts_with("%40%40"));
}

#[test]
fn xn_labels_are_decoded_and_checked() {
    for bad in [
        "xn--",
        "xn---",
        "xn--a",
        "xn--abc-",
        "xn--ls8h-",
        "XN--A.com",
        "a.xn--.b",
    ] {
        assert_eq!(
            parse(&format!("http://{bad}/"), ""),
            Err(Error::DomainToAscii),
            "{bad}"
        );
    }
    // Noncharacters and controls, encoded here.
    for c in ['\u{FDD0}', '\u{FFFF}', '\u{10FFFE}', '\u{85}', '\u{9F}'] {
        let code = weburl::punycode::encode(&['\u{e9}', c]).unwrap();
        assert_eq!(
            parse(&format!("http://xn--{code}/"), ""),
            Err(Error::DomainToAscii),
            "{c:?}"
        );
    }
    for good in ["xn--nxasmq6b.com", "www.xn--bcher-kva.de", "xn--ls8h.la"] {
        assert!(parse(&format!("http://{good}/"), "").is_ok(), "{good}");
    }
    let mut u = url("http://example.net/");
    assert_eq!(u.set_host("xn--"), Err(Error::DomainToAscii));
    assert_eq!(u.href(), "http://example.net/");
}

/// A known gap until the IDNA row: WPT refuses this host because its label
/// decodes to compatibility characters (U+3253 and others) that UTS 46 maps,
/// which only its tables show. When that row lands, this test flips.
#[test]
fn an_xn_label_of_mapped_characters_is_taken_until_uts_46_lands() {
    assert!(parse("http://a.b.c.xn--pokxncvks", "").is_ok());
}

#[test]
fn non_ascii_domains_need_idna_and_say_so() {
    for host in [
        "\u{e9}.com",
        "GOO\u{200b}gle.com",
        "a\u{ad}b",
        "\u{ff11}.com",
        "%C3%A9.com",
    ] {
        assert_eq!(
            parse(&format!("http://{host}/"), ""),
            Err(Error::NeedsIdna),
            "{host:?}"
        );
    }
    assert_eq!(parse("http://%ff/", ""), Err(Error::DomainToAscii));
    assert_eq!(
        weburl::domain_to_unicode("www.XN--bcher-kva.de"),
        "www.b\u{fc}cher.de"
    );
    assert_eq!(weburl::domain_to_unicode("xn--a!.com"), "xn--a!.com");
}
