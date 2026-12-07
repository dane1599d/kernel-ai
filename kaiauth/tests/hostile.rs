//! A hostile server (and a hostile caller): every fault is a named error.
mod common;
use common::*;
use kaiauth::{
    Cred, Error, Kind, Limits, Origin, OriginError, Session, Store, parse_challenges, parse_params,
};

const O: &str = "https://example.org";

fn parse(h: &str) -> Result<usize, Error> {
    parse_challenges(&[h], &lim()).map(|c| c.len())
}

fn start(h: &str) -> Result<Session, Error> {
    Session::start(
        &origin(O),
        Kind::Server,
        &chals_ok(h),
        &store_for(O, REALM),
        CNONCE,
        &lim(),
    )
}

fn chals_ok(h: &str) -> Vec<kaiauth::Challenge> {
    parse_challenges(&[h], &lim()).unwrap()
}

#[test]
fn quotes_and_backslashes() {
    assert_eq!(
        parse("Basic realm=\"unterminated"),
        Err(Error::Unterminated)
    );
    assert_eq!(parse("Basic realm=\""), Err(Error::Unterminated));
    assert_eq!(parse("Basic realm=\"a\\"), Err(Error::TrailingBackslash));
    assert_eq!(parse("Basic realm=\"a\\\""), Err(Error::Unterminated)); // the backslash took the quote
    assert_eq!(
        parse("Basic realm=\"a\"b\""),
        Err(Error::Malformed("expected a comma"))
    );
    assert_eq!(
        parse("Basic realm=\"a\" realm2=\"b\""),
        Err(Error::Malformed("expected a comma"))
    );
    assert!(parse("Basic realm=\"a\\\\\"").is_ok());
}

#[test]
fn control_characters_anywhere() {
    for c in ['\r', '\n', '\0', '\u{1}', '\u{7f}', '\u{1b}'] {
        for h in [
            format!("Basic realm=\"a{c}b\""),
            format!("Basic realm=a{c}b"),
            format!("Basic{c}realm=a"),
            format!("Digest nonce=\"a\\{c}b\""),
            format!("Basic realm=\"a\"{c}, Digest x=y"),
        ] {
            assert_eq!(parse(&h), Err(Error::BadChar), "{h:?}");
        }
    }
    // A tab is white space.
    assert_eq!(parse("Basic\trealm=\"a\"\t, Digest\tx=y"), Ok(2));
    // CR LF in a nonce: refused where it is read.
    assert_eq!(
        parse("Digest realm=\"r\", nonce=\"abc\r\nSet-Cookie: x=y\""),
        Err(Error::BadChar)
    );
}

#[test]
fn duplicates_and_empties() {
    assert_eq!(parse("Digest realm=a, realm=b"), Err(Error::DuplicateParam));
    assert_eq!(parse("Digest realm=a, REALM=b"), Err(Error::DuplicateParam));
    assert_eq!(
        parse("Digest realm=a, qop=\"auth\", Basic realm=b, realm=c"),
        Err(Error::DuplicateParam)
    );
    // `realm=` alone is a token68 (padding), which has no realm.
    assert_eq!(parse("Basic realm="), Ok(1));
    assert_eq!(chals_ok("Basic realm=")[0].token68(), Some("realm="));
    assert_eq!(start("Basic realm=").err(), Some(Error::NoRealm));
    assert_eq!(
        parse("Basic realm=, x=y"),
        Err(Error::Malformed("parameters after a token68"))
    );
    assert_eq!(parse("Basic realm=x, y="), Err(Error::EmptyToken));
    assert_eq!(
        parse("Basic =x"),
        Err(Error::Malformed("a parameter before any scheme"))
    );
    assert_eq!(parse("=x"), Err(Error::EmptyToken));
    assert_eq!(parse("Basic realm=\"\""), Ok(1)); // an empty quoted string is a value
    assert_eq!(parse("Basic realm=\"a\", ="), Err(Error::EmptyToken));
    assert_eq!(parse("Basic \"x\""), Err(Error::EmptyToken));
    assert_eq!(parse("\"Basic\""), Err(Error::EmptyToken));
    assert_eq!(
        parse("Basic realm=a b"),
        Err(Error::Malformed("expected a comma"))
    );
    assert_eq!(
        parse("Basic: realm=a"),
        Err(Error::Malformed("a scheme is followed by a space"))
    );
    assert_eq!(parse("Digest realm"), Ok(1)); // read as a token68
    assert_eq!(
        parse("Digest realm=a x"),
        Err(Error::Malformed("expected a comma"))
    );
    assert_eq!(
        parse("Negotiate abc=, x=y"),
        Err(Error::Malformed("parameters after a token68"))
    );
    // Nothing at all.
    assert_eq!(parse(""), Ok(0));
    assert_eq!(parse(" , ,\t"), Ok(0));
}

#[test]
fn caps() {
    let l = Limits::default();
    // Over-long tokens and values.
    let long = "a".repeat(l.max_value + 1);
    assert_eq!(
        parse(&format!("{long} realm=a")),
        Err(Error::TooLong("scheme"))
    );
    assert_eq!(
        parse(&format!("Basic {long}=a")),
        Err(Error::TooLong("name"))
    );
    assert_eq!(
        parse(&format!("Basic realm={long}")),
        Err(Error::TooLong("value"))
    );
    assert_eq!(
        parse(&format!("Basic realm=\"{long}\"")),
        Err(Error::TooLong("value"))
    );
    assert_eq!(
        parse(&format!("Negotiate {long}")),
        Err(Error::TooLong("token68"))
    );
    assert_eq!(
        parse(&format!("Basic realm=\"{}\"", "a".repeat(l.max_value))),
        Ok(1)
    );
    // The header.
    let big = format!("Basic realm=\"{}\"", "a".repeat(l.max_header));
    assert_eq!(parse(&big), Err(Error::TooLong("header")));
    assert_eq!(parse_params(&big, &l), Err(Error::TooLong("header")));
    // Challenges: in one header, and over several.
    let many: Vec<String> = (0..l.max_challenges).map(|i| format!("S{i} a=b")).collect();
    assert_eq!(parse(&many.join(", ")), Ok(l.max_challenges));
    assert_eq!(
        parse(&format!("{}, Extra", many.join(", "))),
        Err(Error::TooMany("challenges"))
    );
    let hs: Vec<&str> = many.iter().map(String::as_str).collect();
    assert!(parse_challenges(&hs, &l).is_ok());
    let mut more = hs.clone();
    more.push("Extra");
    assert_eq!(
        parse_challenges(&more, &l),
        Err(Error::TooMany("challenges"))
    );
    // Parameters.
    let ps: Vec<String> = (0..=l.max_params).map(|i| format!("p{i}=v")).collect();
    assert_eq!(
        parse(&format!("Digest {}", ps.join(", "))),
        Err(Error::TooMany("parameters"))
    );
    assert_eq!(
        parse(&format!("Digest {}", ps[..l.max_params].join(", "))),
        Ok(1)
    );
    assert_eq!(
        parse_params(&ps.join(", "), &l),
        Err(Error::TooMany("parameters"))
    );
    // Tight limits are honoured.
    let tight = Limits {
        max_challenges: 1,
        max_params: 1,
        max_value: 3,
        max_header: 20,
        max_nonce: 4,
    };
    assert_eq!(
        parse_challenges(&["A, B"], &tight),
        Err(Error::TooMany("challenges"))
    );
    assert_eq!(
        parse_challenges(&["A a=1, b=2"], &tight),
        Err(Error::TooMany("parameters"))
    );
    assert_eq!(
        parse_challenges(&["A a=1234"], &tight),
        Err(Error::TooLong("value"))
    );
    assert_eq!(
        parse_challenges(&["A a=1,,,,,,,,,,,,,,,,,,"], &tight),
        Err(Error::TooLong("header"))
    );
}

#[test]
fn nonce_rules() {
    let st = store_for(O, REALM);
    let go = |nonce: &str| {
        let h = format!("Digest realm=\"{REALM}\", qop=auth, nonce=\"{nonce}\"");
        Session::start(&origin(O), Kind::Server, &chals_ok(&h), &st, CNONCE, &lim()).map(|_| ())
    };
    assert_eq!(go(&"n".repeat(256)), Ok(()));
    assert_eq!(go(&"n".repeat(257)), Err(Error::BadNonce));
    assert_eq!(go(""), Err(Error::BadNonce));
    let none = format!("Digest realm=\"{REALM}\", qop=auth");
    assert_eq!(
        Session::start(
            &origin(O),
            Kind::Server,
            &chals_ok(&none),
            &st,
            CNONCE,
            &lim()
        )
        .err(),
        Some(Error::BadNonce)
    );
    let op = format!(
        "Digest realm=\"{REALM}\", qop=auth, nonce=n, opaque=\"{}\"",
        "o".repeat(257)
    );
    assert_eq!(
        Session::start(
            &origin(O),
            Kind::Server,
            &chals_ok(&op),
            &st,
            CNONCE,
            &lim()
        )
        .err(),
        Some(Error::BadNonce)
    );
}

#[test]
fn algorithms_and_qop() {
    for alg in [
        "SHA-512-256",
        "SHA-512-256-sess",
        "SHA-1",
        "md4",
        "SHA-256 ",
        "",
        "MD5-SESS-X",
        "*",
    ] {
        let h = format!("Digest realm=\"{REALM}\", qop=auth, nonce=n, algorithm=\"{alg}\"");
        assert_eq!(start(&h).err(), Some(Error::UnknownAlgorithm), "{alg:?}");
    }
    // Case is not significant.
    assert!(
        start(&format!(
            "Digest realm=\"{REALM}\", qop=auth, nonce=n, algorithm=sha-256"
        ))
        .is_ok()
    );
    // MD5-sess and SHA-256-sess need a qop.
    for alg in ["MD5-sess", "SHA-256-sess"] {
        let h = format!("Digest realm=\"{REALM}\", nonce=n, algorithm={alg}");
        assert_eq!(start(&h).err(), Some(Error::SessNeedsQop), "{alg}");
    }
    // A qop list with nothing we speak.
    for q in [
        "auth-int",
        "auth-int, other",
        "foo",
        "",
        "authx",
        "AUTH-INT,auth-conf",
    ] {
        let h = format!("Digest realm=\"{REALM}\", nonce=n, qop=\"{q}\"");
        assert_eq!(start(&h).err(), Some(Error::UnknownQop), "{q:?}");
    }
    for q in ["auth", "AUTH", "auth-int, auth", " auth ,auth-int"] {
        let h = format!("Digest realm=\"{REALM}\", nonce=n, qop=\"{q}\"");
        assert!(start(&h).is_ok(), "{q:?}");
    }
    assert_eq!(
        start(&format!(
            "Digest realm=\"{REALM}\", nonce=n, qop=auth, userhash=maybe"
        ))
        .err(),
        Some(Error::Malformed("userhash is true or false"))
    );
    assert_eq!(
        start(&format!(
            "Digest realm=\"{REALM}\", nonce=n, qop=auth, charset=ISO-8859-1"
        ))
        .err(),
        Some(Error::UnknownCharset)
    );
    assert!(
        start(&format!(
            "Digest realm=\"{REALM}\", nonce=n, qop=auth, charset=utf-8"
        ))
        .is_ok()
    );
    assert_eq!(
        start(&format!("Basic realm=\"{REALM}\", charset=\"latin1\"")).err(),
        Some(Error::UnknownCharset)
    );
}

#[test]
fn realm_and_schemes() {
    for h in [
        "Basic",
        "Basic charset=\"UTF-8\"",
        "Digest nonce=n, qop=auth",
    ] {
        assert_eq!(start(h).err(), Some(Error::NoRealm), "{h}");
    }
    assert_eq!(start("Negotiate abc").err(), Some(Error::NoSupportedScheme));
    assert_eq!(
        start("NTLM, Negotiate").err(),
        Some(Error::NoSupportedScheme)
    );
    let st = store_for(O, REALM);
    assert_eq!(
        Session::start(&origin(O), Kind::Server, &[], &st, CNONCE, &lim()).err(),
        Some(Error::NoChallenge)
    );
    // Bearer is ignored when no token is held.
    assert_eq!(
        start("Bearer realm=\"x\"").err(),
        Some(Error::NoSupportedScheme)
    );
}

#[test]
fn mismatched_credentials_and_bad_secrets() {
    let o = origin(O);
    let mut st = Store::new();
    st.add(&o, "r", Cred::token("tok"));
    // A token is not a password.
    assert_eq!(
        Session::start(
            &o,
            Kind::Server,
            &chals_ok("Basic realm=\"r\""),
            &st,
            CNONCE,
            &lim()
        )
        .err(),
        Some(Error::NoCredentials)
    );
    let mut st = Store::new();
    st.add(&o, "r", Cred::password("u", "p"));
    st.add(&o, "", Cred::password("u", "p"));
    // A password is not a token.
    assert_eq!(
        Session::start(
            &o,
            Kind::Server,
            &chals_ok("Bearer realm=\"r\""),
            &st,
            CNONCE,
            &lim()
        )
        .err(),
        Some(Error::NoSupportedScheme)
    );
    // Tokens that are not token68.
    for tok in ["", "a b", "a\r\nb", "a\"b", "=a", "a=b", "caf\u{e9}", ";x"] {
        let mut st = Store::new();
        st.add(&o, "r", Cred::token(tok));
        let r = Session::start(
            &o,
            Kind::Server,
            &chals_ok("Bearer realm=\"r\""),
            &st,
            CNONCE,
            &lim(),
        );
        assert_eq!(r.err(), Some(Error::BadSecret), "{tok:?}");
    }
    // Basic: no colon in the name, no control characters.
    for (u, p) in [
        ("a:b", "p"),
        ("a\nb", "p"),
        ("u", "p\r\nX: y"),
        ("u", "p\0"),
    ] {
        let mut st = Store::new();
        st.add(&o, "r", Cred::password(u, p));
        let mut s = Session::start(
            &o,
            Kind::Server,
            &chals_ok("Basic realm=\"r\""),
            &st,
            CNONCE,
            &lim(),
        )
        .unwrap();
        assert_eq!(
            s.authorize(&o, "GET", "/").err(),
            Some(Error::BadUser),
            "{u:?} {p:?}"
        );
    }
    // Digest: a control character in the name.
    let mut st = Store::new();
    st.add(&o, REALM, Cred::password("a\r\nb", "p"));
    let mut s = Session::start(
        &o,
        Kind::Server,
        &chals_ok(&digest_header("SHA-256")),
        &st,
        CNONCE,
        &lim(),
    )
    .unwrap();
    assert_eq!(s.authorize(&o, "GET", "/").err(), Some(Error::BadUser));
}

#[test]
fn callers_inputs_are_checked_too() {
    let o = origin(O);
    let mut s = digest_session(O, &digest_header("SHA-256"));
    for m in ["", "GE T", "GET\r\n", "G\"T", "caf\u{e9}"] {
        assert_eq!(
            s.authorize(&o, m, "/").err(),
            Some(Error::BadRequest),
            "{m:?}"
        );
    }
    for t in ["", "/a b", "/a\r\nHost: x", "/\u{e9}", "/\t", "/\u{7f}"] {
        assert_eq!(
            s.authorize(&o, "GET", t).err(),
            Some(Error::BadRequest),
            "{t:?}"
        );
    }
    // A target with a quote is escaped, not injected.
    let h = s.authorize(&o, "GET", "/a\"b\\c").unwrap();
    assert!(h.value().contains("uri=\"/a\\\"b\\\\c\""));
    assert!(!h.value().contains(['\r', '\n']));
    // The cnonce.
    let st = store_for(O, REALM);
    let c = chals_ok(&digest_header("SHA-256"));
    for cn in [
        "",
        "short",
        "has space in it",
        "quote\"inside",
        "back\\slash!",
        "new\nline12",
        &"x".repeat(129),
        "\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}",
    ] {
        assert_eq!(
            Session::start(&o, Kind::Server, &c, &st, cn, &lim()).err(),
            Some(Error::BadCnonce),
            "{cn:?}"
        );
    }
    assert!(Session::start(&o, Kind::Server, &c, &st, &"x".repeat(128), &lim()).is_ok());
    assert!(Session::start(&o, Kind::Server, &c, &st, "12345678", &lim()).is_ok());
    // A cnonce is only looked at for Digest.
    let mut b = Store::new();
    b.add(&o, "r", Cred::password("u", "p"));
    assert!(
        Session::start(
            &o,
            Kind::Server,
            &chals_ok("Basic realm=\"r\""),
            &b,
            "",
            &lim()
        )
        .is_ok()
    );
}

#[test]
fn a_wrong_rspauth_is_named() {
    let mut s = digest_session(O, &digest_header("SHA-256"));
    s.authorize(&origin(O), "GET", "/dir/index.html").unwrap();
    assert_eq!(
        s.check_info(&format!("rspauth=\"{SHA256_RESPONSE}\"")),
        Err(Error::BadRspauth)
    );
    assert_eq!(s.check_info("rspauth=\"zz\""), Err(Error::BadRspauth));
    // Malformed info.
    for h in [
        "rspauth",
        "rspauth=\"a",
        "rspauth=a, rspauth=b",
        "=x",
        "a=\"b\"c",
        "a=b\r\nc=d",
    ] {
        assert_eq!(s.check_info(h), Err(Error::BadInfo), "{h:?}");
    }
    // Bearer and Basic sessions ignore the header.
    let st = store_for(O, "r");
    let mut b = Session::start(
        &origin(O),
        Kind::Server,
        &chals_ok("Basic realm=\"r\""),
        &st,
        CNONCE,
        &lim(),
    )
    .unwrap();
    assert_eq!(b.check_info("rspauth=\"x\""), Ok(()));
}

#[test]
fn the_nonce_count_cannot_wrap() {
    // 2^32 - 1 requests is more than a test can send, but the count is a
    // checked u32: it ends in a named error, which the caller answers by
    // asking for a new nonce. Here: a thousand are fine and strictly rising.
    let o = origin(O);
    let mut s = digest_session(O, &digest_header("SHA-256"));
    let mut last = String::new();
    for i in 1..=1000u32 {
        let h = s.authorize(&o, "GET", "/").unwrap();
        let at = h.value().find("nc=").unwrap() + 3;
        let nc = h.value()[at..at + 8].to_string();
        assert_eq!(nc, format!("{i:08x}"));
        assert!(nc > last);
        last = nc;
    }
}

#[test]
fn origins() {
    for (u, want) in [
        ("ftp://x", OriginError::Scheme),
        ("//x", OriginError::Scheme),
        ("example.org", OriginError::Scheme),
        ("https://", OriginError::Host),
        ("https://:443", OriginError::Host),
        ("https://u:p@example.org", OriginError::UserInfo),
        ("https://example.org@evil", OriginError::UserInfo),
        ("https://exa mple", OriginError::Host),
        ("https://a:b:c", OriginError::Host),
        ("https://[::1", OriginError::Host),
        ("https://[::1]x", OriginError::Host),
        ("https://[zz]", OriginError::Host),
        ("https://[]", OriginError::Host),
        ("https://example.org:0", OriginError::Port),
        ("https://example.org:65536", OriginError::Port),
        ("https://example.org:", OriginError::Port),
        ("https://example.org:12a", OriginError::Port),
        ("https://example.org:999999", OriginError::Port),
        ("https://caf\u{e9}", OriginError::Host),
    ] {
        assert_eq!(Origin::parse(u), Err(want), "{u}");
    }
    for (u, host, port, https) in [
        ("https://Example.ORG/path?q#f", "example.org", 443, true),
        ("http://example.org:8080?x", "example.org", 8080, false),
        ("HTTP://[::1]:631/", "[::1]", 631, false),
        ("https://[2001:db8::1]", "[2001:db8::1]", 443, true),
    ] {
        let o = Origin::parse(u).unwrap();
        assert_eq!(
            (o.host(), o.port(), o.is_https()),
            (host, port, https),
            "{u}"
        );
    }
    for (u, lb) in [
        ("http://localhost", false),
        ("http://127.0.0.1", true),
        ("http://127.255.0.9", true),
        ("http://[::1]", true),
        ("http://foo.localhost", false),
        ("http://127.0.0.01", false),
        ("http://[0::0:1]", true),
        ("http://[::ffff:127.0.0.1]", false),
        ("http://[::]", false),
        ("http://127.0.0", false),
        ("http://127.0.0.256", false),
        ("http://128.0.0.1", false),
        ("http://localhost.evil.com", false),
        ("http://127.0.0.1.evil.com", false),
        ("http://[::2]", false),
        ("http://0.0.0.0", false),
        ("http://example.org", false),
    ] {
        assert_eq!(Origin::parse(u).unwrap().is_loopback(), lb, "{u}");
    }
}

#[test]
fn parameters_of_authentication_info() {
    let l = lim();
    let p = parse_params("nextnonce=\"abc\", qop=auth, rspauth=\"01\"", &l).unwrap();
    assert_eq!(p.len(), 3);
    assert_eq!(parse_params("", &l), Ok(vec![]));
    assert_eq!(parse_params("a=b, A=c", &l), Err(Error::DuplicateParam));
    assert_eq!(
        parse_params("a b", &l),
        Err(Error::Malformed("a parameter needs ="))
    );
}

#[test]
fn max_params_is_checked_before_the_first_parameter() {
    let none = Limits {
        max_params: 0,
        ..Limits::default()
    };
    assert_eq!(
        parse_challenges(&["Basic realm=a"], &none),
        Err(Error::TooMany("parameters"))
    );
    assert_eq!(
        parse_params("a=b", &none),
        Err(Error::TooMany("parameters"))
    );
    assert_eq!(parse_challenges(&["Basic"], &none).map(|c| c.len()), Ok(1));
    assert_eq!(
        parse_challenges(&["Negotiate abc"], &none).map(|c| c.len()),
        Ok(1)
    );
    let one = Limits {
        max_params: 1,
        ..Limits::default()
    };
    assert_eq!(parse_params("a=b", &one).map(|p| p.len()), Ok(1));
    assert_eq!(
        parse_params("a=b, c=\"unterminated", &one),
        Err(Error::TooMany("parameters"))
    );
}
