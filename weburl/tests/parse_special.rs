//! Parser cases for special URLs (http, https, ws, ftp): authority and
//! credentials, backslashes, ports, IPv4, IPv6, domains, dot segments, and
//! each component's percent-encode set. Written in by hand: part are WPT
//! urltestdata.json cases, the rest follow the URL Standard in the same shape
//! where WPT has no case. Every case here gives WPT's result. Left out of
//! WPT's cases: hosts that need UTS 46's tables (non-ASCII, which this crate
//! refuses as `NeedsIdna` until the IDNA row; ASCII that UTS 46 maps, such as
//! a soft hyphen; and an `xn--` label whose decoded text only the tables
//! refuse, pinned in hostile.rs as a known gap), and non-UTF-8 encodings.
mod common;
use common::check;

const B: &str = "http://example.org/foo/bar";

#[test]
fn authority_and_credentials() {
    check(&[
        ("http://example.com/", "", Some("http://example.com/")),
        ("HTTP://EXAMPLE.COM", "", Some("http://example.com/")),
        ("http://example\t.\norg", B, Some("http://example.org/")),
        (
            "http://user:pass@foo:21/bar;par?b#c",
            B,
            Some("http://user:pass@foo:21/bar;par?b#c"),
        ),
        ("https://test:@test", "", Some("https://test@test/")),
        ("https://:@test", "", Some("https://test/")),
        ("http::@c:29", B, Some("http://example.org/foo/:@c:29")),
        (
            "http://&a:foo(b]c@d:2/",
            B,
            Some("http://&a:foo(b%5Dc@d:2/"),
        ),
        ("http://::@c@d:2", B, Some("http://:%3A%40c@d:2/")),
        ("http://foo.com:b@d/", B, Some("http://foo.com:b@d/")),
        (
            "http://@www.example.com",
            "",
            Some("http://www.example.com/"),
        ),
        ("http://a:b@/www.example.com", "", None),
        ("http://@:www.example.com", "", None),
        ("http://a@b@c/", "", Some("http://a%40b@c/")),
        (
            "http://user:pa:ss@host/",
            "",
            Some("http://user:pa%3Ass@host/"),
        ),
        ("http://", "", None),
        ("http:///", "", None),
        ("http://?", "", None),
        ("http://#", "", None),
    ]);
}

#[test]
fn backslashes_are_slashes_in_special_urls() {
    check(&[
        (
            "http:\\\\www.google.com\\foo",
            "",
            Some("http://www.google.com/foo"),
        ),
        ("\\\\x\\hello", B, Some("http://x/hello")),
        ("/\\server/file", B, Some("http://server/file")),
        (
            "http://evil.com\\@good.com/",
            "",
            Some("http://evil.com/@good.com/"),
        ),
        ("http:/\\/\\host", "", Some("http://host/")),
        (
            "http:/example.com/",
            B,
            Some("http://example.org/example.com/"),
        ),
        (
            "http:example.com/",
            B,
            Some("http://example.org/foo/example.com/"),
        ),
        ("https:example.com/", B, Some("https://example.com/")),
    ]);
}

#[test]
fn ports() {
    check(&[
        ("http://f:00000000000000/c", B, Some("http://f:0/c")),
        ("http://f:00000000000000000000080/c", B, Some("http://f/c")),
        ("http://f:0/c", B, Some("http://f:0/c")),
        ("http://f:65535/c", B, Some("http://f:65535/c")),
        ("http://f:65536/c", B, None),
        ("http://f:999999/c", B, None),
        ("http://f:b/c", B, None),
        ("http://f: /c", B, None),
        ("http://f:\n/c", B, Some("http://f/c")),
        ("http://f:21 /b ? d # e ", B, None),
        (
            "http://f:21/ b ? d # e ",
            B,
            Some("http://f:21/%20b%20?%20d%20#%20e"),
        ),
        ("http://example.com:80/", "", Some("http://example.com/")),
        ("https://example.com:443/", "", Some("https://example.com/")),
        (
            "http://example.com:443/",
            "",
            Some("http://example.com:443/"),
        ),
        ("ws://x:80", "", Some("ws://x/")),
        ("wss://x:443", "", Some("wss://x/")),
        ("ftp://x:21/", "", Some("ftp://x/")),
        ("ftp://x:80/", "", Some("ftp://x:80/")),
    ]);
}

#[test]
fn ipv4_in_every_form() {
    check(&[
        ("http://0x7f.1/", "", Some("http://127.0.0.1/")),
        ("http://192.0x00A80001", "", Some("http://192.168.0.1/")),
        ("http://0Xc0.0250.01", "", Some("http://192.168.0.1/")),
        (
            "http://%30%78%63%30%2e%30%32%35%30.01",
            "",
            Some("http://192.168.0.1/"),
        ),
        ("http://2130706433/", "", Some("http://127.0.0.1/")),
        ("http://017700000001/", "", Some("http://127.0.0.1/")),
        ("http://4294967295/", "", Some("http://255.255.255.255/")),
        ("http://4294967296/", "", None),
        ("http://0x100000000/", "", None),
        ("http://256.256.256.256/", "", None),
        ("http://999999999999999999999999999/", "", None),
        ("http://1.2.3.4.5/", "", None),
        ("http://1.2.3.4./", "", Some("http://1.2.3.4/")),
        ("http://1.2.3.09/", "", None),
        ("http://foo.09/", "", None),
        ("http://foo.0x/", "", None),
        ("http://foo.0x4/", "", None),
        ("http://0x/", "", Some("http://0.0.0.0/")),
        ("http://09.com/", "", Some("http://09.com/")),
        ("http://1.2.3.4.5.com/", "", Some("http://1.2.3.4.5.com/")),
        ("http://0..0x300/", "", None),
        ("http://0..0x300./", "", None),
        ("http://256.0.0.1.test/", "", Some("http://256.0.0.1.test/")),
    ]);
}

#[test]
fn ipv6() {
    check(&[
        ("http://[1:0::]", "", Some("http://[1::]/")),
        (
            "http://[0:0:0:0:0:0:13.1.68.3]",
            "",
            Some("http://[::d01:4403]/"),
        ),
        ("http://[::127.0.0.1]", "", Some("http://[::7f00:1]/")),
        (
            "http://[::ffff:1.2.3.4]",
            "",
            Some("http://[::ffff:102:304]/"),
        ),
        (
            "http://[1:2:3:4:5:6:7:8]/",
            "",
            Some("http://[1:2:3:4:5:6:7:8]/"),
        ),
        (
            "http://[0:1:0:1:0:1:0:1]",
            "",
            Some("http://[0:1:0:1:0:1:0:1]/"),
        ),
        (
            "http://[1:0:1:0:1:0:1:0]",
            "",
            Some("http://[1:0:1:0:1:0:1:0]/"),
        ),
        (
            "http://[2001:db8::1:0:0:1]",
            "",
            Some("http://[2001:db8::1:0:0:1]/"),
        ),
        ("http://[0:0::0:0:8]", "", Some("http://[::8]/")),
        ("http://[::]", "", Some("http://[::]/")),
        ("http://[::1]:8080/", "", Some("http://[::1]:8080/")),
        ("http://[ABCD::]", "", Some("http://[abcd::]/")),
        ("http://[1:2:3:4:5:6:7:8:9]", "", None),
        ("http://[1:2:3:4:5:6:7]", "", None),
        ("http://[::1.2.3.]", "", None),
        ("http://[::1.2.3.4x]", "", None),
        ("http://[::1.2.3]", "", None),
        ("http://[::1.]", "", None),
        ("http://[::1.2.3.04]", "", None),
        ("http://[::256.0.0.1]", "", None),
        ("http://[1:2:3:4:5:6:7:1.2.3.4]", "", None),
        ("http://[1::2::3]", "", None),
        ("http://[:1]", "", None),
        ("http://[1:]", "", None),
        ("http://[12345::]", "", None),
        ("http://[google.com]", "", None),
        ("http://[::1", "", None),
        ("http://[::1]x/", "", None),
    ]);
}

#[test]
fn domains() {
    check(&[
        ("http://ExAmPlE.CoM", "", Some("http://example.com/")),
        ("http://%41.com", "", Some("http://a.com/")),
        (
            "http://xn--nxasmq6b.com/",
            "",
            Some("http://xn--nxasmq6b.com/"),
        ),
        (
            "http://XN--NXASMQ6B.COM/",
            "",
            Some("http://xn--nxasmq6b.com/"),
        ),
        ("https://xn--/", "", None),
        ("http://xn--a/", "", None),
        (
            "http://xn--zca.xn--zca",
            "",
            Some("http://xn--zca.xn--zca/"),
        ),
        ("http://a.xn--/", "", None),
        ("http://xn---/", "", None),
        ("http://a.b-c_d.e/", "", Some("http://a.b-c_d.e/")),
        ("http://localhost", "", Some("http://localhost/")),
        ("http://a b/", "", None),
        ("http://a<b", "", None),
        ("http://a>b", "", None),
        ("http://a^b", "", None),
        ("http://a|b", "", None),
        ("http://a%25b/", "", None),
        ("http://%zz", "", None),
        ("http://a%00b/", "", None),
        ("http://a%20b/", "", None),
        ("http://\u{7f}.com", "", None),
        ("http://%ff/", "", None),
        ("http://./", "", Some("http://./")),
        ("http://../", "", Some("http://../")),
    ]);
}

#[test]
fn dot_segments() {
    check(&[
        (
            "http://example.com/foo/../bar",
            "",
            Some("http://example.com/bar"),
        ),
        (
            "http://example.com/foo/./",
            "",
            Some("http://example.com/foo/"),
        ),
        (
            "http://example.com/foo/%2e%2E/bar",
            "",
            Some("http://example.com/bar"),
        ),
        (
            "http://example.com/foo/%2e",
            "",
            Some("http://example.com/foo/"),
        ),
        (
            "http://example.com/foo/.%2e",
            "",
            Some("http://example.com/"),
        ),
        (
            "http://example.com/foo/%2E.",
            "",
            Some("http://example.com/"),
        ),
        (
            "http://example.com/../../..",
            "",
            Some("http://example.com/"),
        ),
        (
            "http://example.com/foo/..bar",
            "",
            Some("http://example.com/foo/..bar"),
        ),
        (
            "http://example.com/foo/bar/..",
            "",
            Some("http://example.com/foo/"),
        ),
        (
            "http://example.com/foo/%2e%2",
            "",
            Some("http://example.com/foo/%2e%2"),
        ),
        (
            "http://example.com////../..",
            "",
            Some("http://example.com//"),
        ),
        (
            "http://example.com/foo\\..\\bar",
            "",
            Some("http://example.com/bar"),
        ),
        (
            "http://example.com/%2e%2e%2fx",
            "",
            Some("http://example.com/%2e%2e%2fx"),
        ),
    ]);
}

#[test]
fn percent_encode_sets() {
    check(&[
        (
            "http://example.com/foo\t\u{91}%91",
            "",
            Some("http://example.com/foo%C2%91%91"),
        ),
        (
            "http://example.com/\u{e9}",
            "",
            Some("http://example.com/%C3%A9"),
        ),
        (
            "http://example.com/\"quoted\"",
            "",
            Some("http://example.com/%22quoted%22"),
        ),
        (
            "http://example.com/foo^bar",
            "",
            Some("http://example.com/foo%5Ebar"),
        ),
        (
            "http://example.com/{}`|",
            "",
            Some("http://example.com/%7B%7D%60|"),
        ),
        (
            "http://example.com/a b",
            "",
            Some("http://example.com/a%20b"),
        ),
        (
            "http://example.com/?a b'c\"<>`#",
            "",
            Some("http://example.com/?a%20b%27c%22%3C%3E`#"),
        ),
        (
            "http://example.com/#a b`<>\"",
            "",
            Some("http://example.com/#a%20b%60%3C%3E%22"),
        ),
        (
            "http://www.google.com/foo?bar=baz# \u{bb}",
            "",
            Some("http://www.google.com/foo?bar=baz#%20%C2%BB"),
        ),
        (
            "http://example.com/#\u{0}x",
            "",
            Some("http://example.com/#%00x"),
        ),
        ("http://example.com/?#?", "", Some("http://example.com/?#?")),
    ]);
}
