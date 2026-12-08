//! Parser cases for relative references, `file:` URLs and non-special URLs
//! (opaque hosts and opaque paths). Written in by hand: part are WPT
//! urltestdata.json cases, the rest (RFC 3986's examples among them) follow
//! the URL Standard where WPT has no case; all checked against the WPT file of
//! 2026-12-08, none disagrees.
mod common;
use common::check;

const B: &str = "http://example.org/foo/bar";
const R: &str = "http://a/b/c/d;p?q";
const F: &str = "file:///tmp/mock/path";

#[test]
fn relative_references() {
    check(&[
        ("g", R, Some("http://a/b/c/g")),
        ("./g", R, Some("http://a/b/c/g")),
        ("g/", R, Some("http://a/b/c/g/")),
        ("/g", R, Some("http://a/g")),
        ("//g", R, Some("http://g/")),
        ("?y", R, Some("http://a/b/c/d;p?y")),
        ("g?y", R, Some("http://a/b/c/g?y")),
        ("#s", R, Some("http://a/b/c/d;p?q#s")),
        ("g;x", R, Some("http://a/b/c/g;x")),
        ("", R, Some("http://a/b/c/d;p?q")),
        (".", R, Some("http://a/b/c/")),
        ("..", R, Some("http://a/b/")),
        ("../..", R, Some("http://a/")),
        ("../../../g", R, Some("http://a/g")),
        ("/./g", R, Some("http://a/g")),
        ("g.", R, Some("http://a/b/c/g.")),
        (".g", R, Some("http://a/b/c/.g")),
        ("http:g", R, Some("http://a/b/c/g")),
        (
            "\t   :foo.com   \n",
            B,
            Some("http://example.org/foo/:foo.com"),
        ),
        (" foo.com  ", B, Some("http://example.org/foo/foo.com")),
        ("a:\t foo.com", B, Some("a: foo.com")),
        ("lolscheme:x x#x x", "", Some("lolscheme:x x#x%20x")),
        ("1http://x", "", None),
        ("a+b-c.d:x", "", Some("a+b-c.d:x")),
        ("HtTp://x", "", Some("http://x/")),
        ("x", "", None),
        ("", "", None),
    ]);
}

#[test]
fn file_urls() {
    check(&[
        ("file:///C:/", "", Some("file:///C:/")),
        ("file://localhost/", "", Some("file:///")),
        ("file://LOCALHOST/x", "", Some("file:///x")),
        ("file:c:\\foo\\bar.html", F, Some("file:///c:/foo/bar.html")),
        ("C|/foo/bar", F, Some("file:///C:/foo/bar")),
        ("/C|\\foo\\bar", F, Some("file:///C:/foo/bar")),
        ("//C|/foo/bar", F, Some("file:///C:/foo/bar")),
        ("file://example.net/C:/", "", Some("file://example.net/C:/")),
        ("file://1.2.3.4/C:/", "", Some("file://1.2.3.4/C:/")),
        ("file:///C:/../../../..", "", Some("file:///C:/")),
        ("file:..", "http://www.example.com/test", Some("file:///")),
        ("file:?q=v", "", Some("file:///?q=v")),
        ("file:", "", Some("file:///")),
        ("file:#frag", "", Some("file:///#frag")),
        ("/", "file:///C:/a/b", Some("file:///C:/")),
        ("//d:", "file:///C:/a/b", Some("file:///d:")),
        ("//d:/..", "file:///C:/a/b", Some("file:///d:/")),
        ("..", "file:///C:/", Some("file:///C:/")),
        ("file:/C|/", "", Some("file:///C:/")),
        ("file:\\\\//", "", Some("file:////")),
        (
            "file://spec.whatwg.org/",
            "",
            Some("file://spec.whatwg.org/"),
        ),
        ("file://a:1/", "", None),
        ("file://user@host/", "", None),
        ("?x", "file:///a/b?y#z", Some("file:///a/b?x")),
        ("#x", "file:///a/b?y#z", Some("file:///a/b?y#x")),
        ("", "file:///a/b?y#z", Some("file:///a/b?y")),
        ("x", "file:///a/b?y#z", Some("file:///a/x")),
    ]);
}

#[test]
fn non_special_urls() {
    check(&[
        ("sc://\u{f1}", "", Some("sc://%C3%B1")),
        ("sc://\u{0}/", "", None),
        ("sc:// /", "", None),
        ("sc://:/", "", None),
        ("sc://:12/", "", None),
        ("sc://[/", "", None),
        ("sc://\\/", "", None),
        ("sc://x/", "", Some("sc://x/")),
        ("sc://", "", Some("sc://")),
        ("sc:///", "", Some("sc:///")),
        ("sc://x:12/", "", Some("sc://x:12/")),
        (
            "sc://evil.com\\@good.com/",
            "",
            Some("sc://evil.com%5C@good.com/"),
        ),
        ("sc://127.1/", "", Some("sc://127.1/")),
        ("sc://[::1]/", "", Some("sc://[::1]/")),
        ("sc:/a/../b", "", Some("sc:/b")),
        ("sc:\\../", "", Some("sc:\\../")),
        ("sc::a@example.net", "", Some("sc::a@example.net")),
        ("sc://x/?'", "", Some("sc://x/?'")),
        ("non-spec:/.//", "", Some("non-spec:/.//")),
        ("non-spec:/..//", "", Some("non-spec:/.//")),
        ("non-spec:/a/..//", "", Some("non-spec:/.//")),
        ("non-spec:/.//path", "", Some("non-spec:/.//path")),
        ("path", "non-spec:/.//p", Some("non-spec:/.//path")),
        ("../path", "non-spec:/.//p", Some("non-spec:/path")),
        ("javascript:/../", "", Some("javascript:/")),
        ("mailto:x@y", "", Some("mailto:x@y")),
        ("data:a ?x", "", Some("data:a%20?x")),
        ("data:a #x", "", Some("data:a%20#x")),
        ("data:text/plain,a b", "", Some("data:text/plain,a b")),
        ("x", "sc:a", None),
        ("?x", "sc:a", None),
        ("#f", "sc:a", Some("sc:a#f")),
        ("x", "sc://h/a/b", Some("sc://h/a/x")),
        ("//y", "sc://h/a/b", Some("sc://y")),
    ]);
}
