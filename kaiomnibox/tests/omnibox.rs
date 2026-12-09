use kaiomnibox::{Decision, SearchTemplate, decide};

const T: &str = "https://search.example/find?q=%s&hl=en";

fn t() -> SearchTemplate {
    SearchTemplate::new(T).unwrap()
}

fn nav(typed: &str) -> (String, bool) {
    match decide(typed, &t()) {
        Ok(Decision::Navigate {
            url,
            guessed_scheme,
        }) => (url.href(), guessed_scheme),
        other => panic!("{typed:?}: {other:?}"),
    }
}

fn find(typed: &str) -> String {
    match decide(typed, &t()) {
        Ok(Decision::Search(url)) => url.href(),
        other => panic!("{typed:?}: {other:?}"),
    }
}

#[test]
fn a_scheme_given_is_kept() {
    assert_eq!(
        nav("http://example.com"),
        ("http://example.com/".into(), false)
    );
    assert_eq!(
        nav("https://example.com/a?b#c"),
        ("https://example.com/a?b#c".into(), false)
    );
    assert_eq!(
        nav("HTTPS://Example.COM"),
        ("https://example.com/".into(), false)
    );
    assert_eq!(
        nav("http://localhost:8080/x"),
        ("http://localhost:8080/x".into(), false)
    );
    // Typed as a URL, userinfo is a URL's.
    assert_eq!(
        nav("https://user@example.com").0,
        "https://user@example.com/"
    );
}

#[test]
fn a_bare_host_gets_https_and_says_it_was_a_guess() {
    assert_eq!(nav("example.com"), ("https://example.com/".into(), true));
    assert_eq!(
        nav("example.com/path/x?y=1"),
        ("https://example.com/path/x?y=1".into(), true)
    );
    assert_eq!(
        nav("www.example.co.uk"),
        ("https://www.example.co.uk/".into(), true)
    );
    assert_eq!(
        nav("example.com:8443/a"),
        ("https://example.com:8443/a".into(), true)
    );
    assert_eq!(nav("localhost"), ("https://localhost/".into(), true));
    assert_eq!(
        nav("localhost:3000"),
        ("https://localhost:3000/".into(), true)
    );
    assert_eq!(
        nav("LocalHost:3000/x"),
        ("https://localhost:3000/x".into(), true)
    );
    assert_eq!(
        nav("127.0.0.1:8080"),
        ("https://127.0.0.1:8080/".into(), true)
    );
    assert_eq!(nav("192.168.1.1"), ("https://192.168.1.1/".into(), true));
    assert_eq!(nav("[::1]"), ("https://[::1]/".into(), true));
    assert_eq!(nav("[::1]:8080/x"), ("https://[::1]:8080/x".into(), true));
    assert_eq!(
        nav("[2001:db8::1]:443"),
        ("https://[2001:db8::1]/".into(), true)
    );
}

#[test]
fn everything_else_is_a_search_with_the_query_encoded() {
    assert_eq!(
        find("rust lang"),
        "https://search.example/find?q=rust%20lang&hl=en"
    );
    assert_eq!(find("cats"), "https://search.example/find?q=cats&hl=en");
    assert_eq!(
        find("what is 1+1?"),
        "https://search.example/find?q=what%20is%201%2B1%3F&hl=en"
    );
    assert_eq!(
        find("a b.com"),
        "https://search.example/find?q=a%20b.com&hl=en"
    );
    assert_eq!(find("?rust"), "https://search.example/find?q=rust&hl=en");
    assert_eq!(
        find("?  example.com"),
        "https://search.example/find?q=example.com&hl=en"
    );
    assert_eq!(find("1.2"), "https://search.example/find?q=1.2&hl=en");
    assert_eq!(
        find("3.14159"),
        "https://search.example/find?q=3.14159&hl=en"
    );
    assert_eq!(find("v1.2.3"), "https://search.example/find?q=v1.2.3&hl=en");
    assert_eq!(
        find("note:buy milk"),
        "https://search.example/find?q=note%3Abuy%20milk&hl=en"
    );
    assert_eq!(find("c:foo"), "https://search.example/find?q=c%3Afoo&hl=en");
    // Non-ASCII goes as UTF-8.
    assert_eq!(
        find("한글 입력"),
        "https://search.example/find?q=%ED%95%9C%EA%B8%80%20%EC%9E%85%EB%A0%A5&hl=en"
    );
}

#[test]
fn spaces_around_are_dropped() {
    assert_eq!(
        nav("  example.com \t"),
        ("https://example.com/".into(), true)
    );
    assert_eq!(
        nav("\texample.com\n"),
        ("https://example.com/".into(), true)
    );
    assert_eq!(
        find("  hello  "),
        "https://search.example/find?q=hello&hl=en"
    );
}

#[test]
fn a_bare_user_at_host_is_a_search_but_a_typed_url_keeps_its_userinfo() {
    assert_eq!(
        find("user@example.com"),
        "https://search.example/find?q=user%40example.com&hl=en"
    );
    assert_eq!(
        find("example.com@evil.test"),
        "https://search.example/find?q=example.com%40evil.test&hl=en"
    );
    let (href, guessed) = nav("http://user:pw@example.com/");
    assert_eq!(
        (href.as_str(), guessed),
        ("http://user:pw@example.com/", false)
    );
}

#[test]
fn templates_are_checked() {
    use kaiomnibox::BadTemplate as B;
    for (tpl, want) in [
        ("https://x.test/?q=", B::Placeholder),
        ("https://x.test/?q=%s&r=%s", B::Placeholder),
        ("https://x.test/?q=%s%s", B::Placeholder),
        ("ftp://x.test/?q=%s", B::NotHttp),
        ("//x.test/?q=%s", B::NotHttp),
        ("x.test/?q=%s", B::NotHttp),
        ("https://%s.test/", B::Placement),
        ("https://x.test%s", B::Placement),
        ("https://x%s.test/", B::Placement),
        ("https://x.test/#%s", B::Placement),
        ("https://x.test/?q#%s", B::Placement),
        ("https://x.test:%s/", B::Placement),
        ("https://a b/?q=%s", B::Invalid),
    ] {
        assert_eq!(SearchTemplate::new(tpl).err(), Some(want), "{tpl}");
    }
    assert!(SearchTemplate::new("http://x.test/s/%s").is_ok());
    assert!(SearchTemplate::new("HTTPS://x.test/?q=%s#top").is_ok());
    let long = format!("https://x.test/{}?q=%s", "a".repeat(2048));
    assert_eq!(SearchTemplate::new(&long).err(), Some(B::TooLong));
}

#[test]
fn the_query_cannot_change_where_the_search_goes() {
    // `%s` in the query is data, once.
    assert_eq!(find("%s"), "https://search.example/find?q=%25s&hl=en");
    assert_eq!(
        find("100% sure"),
        "https://search.example/find?q=100%25%20sure&hl=en"
    );
    // Delimiters and a fake host are encoded.
    let u = find("a&hl=fr#x/../..");
    assert_eq!(
        u,
        "https://search.example/find?q=a%26hl%3Dfr%23x%2F..%2F..&hl=en"
    );
    let u = find("see https://evil.test@x y");
    assert!(u.starts_with("https://search.example/find?q="), "{u}");
}
