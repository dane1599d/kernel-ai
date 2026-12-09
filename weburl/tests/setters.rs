//! Cases for each URL API setter: what is ignored, what is partly applied,
//! and the percent-encode set each component uses. Written in by hand: 55 are
//! WPT setters_tests.json cases, the rest follow the URL Standard where WPT has
//! none. Every case here gives WPT's result.
mod common;
use common::url;
use weburl::Url;

/// Runs `set` with `value` on `href`, and checks the new href and that it
/// reads back as the same URL.
fn set(
    href: &str,
    value: &str,
    setter: fn(&mut Url, &str) -> Result<(), weburl::Error>,
    want: &str,
) {
    let mut u = url(href);
    let _ = setter(&mut u, value);
    assert_eq!(u.href(), want, "{href:?} given {value:?}");
    assert_eq!(url(&u.href()), u, "{want:?} reads back differently");
}

const ALL: &str =
    "\u{0}\u{1}\t\n\r\u{1f} !\"#$%&'()*+,-./09:;<=>?@AZ[\\]^_`az{|}~\u{7f}\u{80}\u{81}\u{c9}\u{e9}";

#[test]
fn protocol() {
    let s = Url::set_protocol;
    set("http://example.net", "b", s, "http://example.net/");
    set("http://example.net", "https", s, "https://example.net/");
    set("http://example.net:443", "https", s, "https://example.net/");
    set("http://example.net", "file", s, "file://example.net/");
    set(
        "http://test@example.net",
        "file",
        s,
        "http://test@example.net/",
    );
    set(
        "http://example.net:8080",
        "file",
        s,
        "http://example.net:8080/",
    );
    set("file:///test", "https", s, "file:///test");
    set("mailto:me@example.net", "http", s, "mailto:me@example.net");
    set("ssh://me@example.net", "http", s, "ssh://me@example.net");
    set(
        "http://example.net",
        "https:foo : bar",
        s,
        "https://example.net/",
    );
    set(
        "data:text/html,<p>Test",
        "view-source+data:foo",
        s,
        "view-source+data:text/html,<p>Test",
    );
    set("http://example.net", "\u{e9}", s, "http://example.net/");
    set("http://example.net", "", s, "http://example.net/");
}

#[test]
fn username_and_password() {
    let (u, p) = (Url::set_username, Url::set_password);
    set("unix:/run/foo.socket", "me", u, "unix:/run/foo.socket");
    set("http://example.net", "me", u, "http://me@example.net/");
    set(
        "http://:secret@example.net",
        "me",
        u,
        "http://me:secret@example.net/",
    );
    set("http://me@example.net", "", u, "http://example.net/");
    set(
        "file:///home/me/index.html",
        "me",
        u,
        "file:///home/me/index.html",
    );
    set("sc:///p", "me", u, "sc:///p");
    let enc = "%00%01%09%0A%0D%1F%20!%22%23$%&'()*+,-.%2F09%3A%3B%3C%3D%3E%3F%40AZ%5B%5C%5D%5E_%60az%7B%7C%7D~%7F%C2%80%C2%81%C3%89%C3%A9";
    set(
        "http://example.net",
        ALL,
        u,
        &format!("http://{enc}@example.net/"),
    );
    set(
        "http://example.net",
        ALL,
        p,
        &format!("http://:{enc}@example.net/"),
    );
    set(
        "http://me@example.net",
        "secret",
        p,
        "http://me:secret@example.net/",
    );
    set("http://:secret@example.net", "", p, "http://example.net/");
}

#[test]
fn host_and_hostname() {
    let (h, n) = (Url::set_host, Url::set_hostname);
    set(
        "http://example.net",
        "example.com:8080",
        h,
        "http://example.com:8080/",
    );
    set(
        "http://example.net:8080",
        "example.com",
        h,
        "http://example.com:8080/",
    );
    set(
        "http://example.net:8080",
        "example.com:",
        h,
        "http://example.com:8080/",
    );
    set(
        "http://example.net",
        "example.com:65536",
        h,
        "http://example.com/",
    );
    set(
        "http://example.net/path",
        "example.com/stuff",
        h,
        "http://example.com/path",
    );
    set(
        "http://example.net/path",
        "example.com?stuff",
        h,
        "http://example.com/path",
    );
    set(
        "http://example.net",
        "example.com:8080stuff2",
        h,
        "http://example.com:8080/",
    );
    set(
        "http://example.net",
        "example.com\\stuff",
        h,
        "http://example.com/",
    );
    set(
        "http://example.net",
        "0x7F000001:8080",
        h,
        "http://127.0.0.1:8080/",
    );
    set(
        "mailto:me@example.net",
        "example.com",
        h,
        "mailto:me@example.net",
    );
    set("http://example.net", "", h, "http://example.net/");
    set("sc://x/", "", h, "sc:///");
    set("sc://x/", "\u{0}", h, "sc://x/");
    set("sc://y/", "x:123", h, "sc://x:123/");
    set(
        "http://example.net",
        "[::1.2.3.4x]",
        h,
        "http://example.net/",
    );
    set("file://y/", "x:123", h, "file://y/");
    set("file://y/", "loc%41lhost", h, "file:///");
    set(
        "view-source+http://example.net/path",
        "example.com\\stuff",
        h,
        "view-source+http://example.net/path",
    );
    set("sc://me@x/", "", h, "sc://me@x/");
    set(
        "http://example.net:8080",
        "example.com:8080",
        n,
        "http://example.net:8080/",
    );
    set(
        "http://example.net",
        "example.com/stuff",
        n,
        "http://example.com/",
    );
    set("sc://x:12/", "", n, "sc://x:12/");
    set("sc://x/", "", n, "sc:///");
    set("http://example.net", "a b", n, "http://example.net/");
}

#[test]
fn port() {
    let s = Url::set_port;
    set("http://example.net:8080", "", s, "http://example.net/");
    set("http://example.net", "8080", s, "http://example.net:8080/");
    set("http://example.net:8080", "80", s, "http://example.net/");
    set("https://example.net:4433", "443", s, "https://example.net/");
    set(
        "http://example.net",
        "8080stuff",
        s,
        "http://example.net:8080/",
    );
    set(
        "http://example.net",
        "8080/stuff",
        s,
        "http://example.net:8080/",
    );
    set(
        "http://example.net:8080",
        "65536",
        s,
        "http://example.net:8080/",
    );
    set(
        "http://example.net:8080",
        "randomstring",
        s,
        "http://example.net:8080/",
    );
    set(
        "http://example.net",
        "\t8080",
        s,
        "http://example.net:8080/",
    );
    set("http://example.net", "0", s, "http://example.net:0/");
    set("file://test/", "12", s, "file://test/");
    set("unix:/run/foo.socket", "12", s, "unix:/run/foo.socket");
    set("sc://x/", "12", s, "sc://x:12/");
    set(
        "non-special://example.net:8080/path",
        "12",
        s,
        "non-special://example.net:12/path",
    );
}

#[test]
fn pathname() {
    let s = Url::set_pathname;
    set("mailto:me@example.net", "/foo", s, "mailto:me@example.net");
    set(
        "unix:/run/foo.socket?timeout=10",
        "/var/log/../run/bar.socket",
        s,
        "unix:/var/run/bar.socket?timeout=10",
    );
    set(
        "https://example.net#nav",
        "home",
        s,
        "https://example.net/home#nav",
    );
    set(
        "https://example.net#nav",
        "../home",
        s,
        "https://example.net/home#nav",
    );
    set(
        "a:/",
        ALL,
        s,
        "a:/%00%01%1F%20!%22%23$%&'()*+,-./09:;%3C=%3E%3F@AZ[\\]%5E_%60az%7B|%7D~%7F%C2%80%C2%81%C3%89%C3%A9",
    );
    set(
        "http://example.net/home?lang=fr#nav",
        "\\a\\%2E\\b\\%2e.\\c",
        s,
        "http://example.net/a/c?lang=fr#nav",
    );
    set(
        "view-source+http://example.net/home?lang=fr#nav",
        "\\a\\%2E\\b\\%2e.\\c",
        s,
        "view-source+http://example.net/\\a\\%2E\\b\\%2e.\\c?lang=fr#nav",
    );
    set("sc://example.net", "?", s, "sc://example.net/%3F");
    set("sc://example.net", "#", s, "sc://example.net/%23");
    set("file://monkey/", "\\\\", s, "file://monkey//");
    set("file:///unicorn", "//\\/", s, "file://////");
    set("file:///unicorn", "//monkey/..//", s, "file://///");
    set("non-spec:/", "/.//p", s, "non-spec:/.//p");
    set("non-spec:/", "/..//p", s, "non-spec:/.//p");
    set("non-spec:/", "//p", s, "non-spec:/.//p");
    set("sc:", "x", s, "sc:");
}

#[test]
fn search_and_hash() {
    let (q, h) = (Url::set_search, Url::set_hash);
    set(
        "https://example.net#nav",
        "lang=fr",
        q,
        "https://example.net/?lang=fr#nav",
    );
    set(
        "https://example.net?lang=en-US#nav",
        "",
        q,
        "https://example.net/#nav",
    );
    set(
        "https://example.net?lang=en-US#nav",
        "?",
        q,
        "https://example.net/?#nav",
    );
    set("https://example.net", "#x", q, "https://example.net/?%23x");
    set(
        "a:/",
        ALL,
        q,
        "a:/?%00%01%1F%20!%22%23$%&'()*+,-./09:;%3C=%3E?@AZ[\\]^_`az{|}~%7F%C2%80%C2%81%C3%89%C3%A9",
    );
    set(
        "http://example.net/",
        ALL,
        q,
        "http://example.net/?%00%01%1F%20!%22%23$%&%27()*+,-./09:;%3C=%3E?@AZ[\\]^_`az{|}~%7F%C2%80%C2%81%C3%89%C3%A9",
    );
    set("data:space ?query", "", q, "data:space%20");
    set("data:space #frag", "", h, "data:space%20");
    set(
        "https://example.net",
        "main",
        h,
        "https://example.net/#main",
    );
    set("https://example.net#nav", "#", h, "https://example.net/#");
    set("https://example.net#nav", "", h, "https://example.net/");
    set(
        "a:/",
        ALL,
        h,
        "a:/#%00%01%1F%20!%22#$%&'()*+,-./09:;%3C=%3E?@AZ[\\]^_%60az{|}~%7F%C2%80%C2%81%C3%89%C3%A9",
    );
    set(
        "javascript:alert(1)",
        "castle",
        h,
        "javascript:alert(1)#castle",
    );
}

#[test]
fn protocol_to_file_keeps_localhost_until_parsed_again() {
    let mut u = url("http://localhost/x");
    u.set_protocol("file").unwrap();
    assert_eq!(u.href(), "file://localhost/x");
    let again = url(&u.href());
    assert_eq!(again.href(), "file:///x");
    assert_eq!(url(&again.href()), again);
}

#[test]
fn href_without_its_fragment() {
    let u = url("https://u:p@example.net:8/a?q#frag");
    assert_eq!(u.href_without_fragment(), "https://u:p@example.net:8/a?q");
    assert_eq!(url("sc:opaque#f").href_without_fragment(), "sc:opaque");
    assert_eq!(
        url("non-spec:/.//p#").href_without_fragment(),
        "non-spec:/.//p"
    );
    assert_eq!(url("http://x/#").href(), "http://x/#");
}

#[test]
fn href() {
    let mut u = url("http://example.net/");
    assert!(u.set_href("not a url").is_err());
    assert_eq!(u.href(), "http://example.net/");
    u.set_href("  https://x/y  ").unwrap();
    assert_eq!(u.href(), "https://x/y");
}
