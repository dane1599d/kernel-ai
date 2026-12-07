//! Choosing, retrying, protection spaces, redirects, secrets.
mod common;
use common::*;
use kaiauth::{Cred, Error, Header, Kind, Next, Origin, Scheme, Secret, Session, Store, clean};

const O: &str = "https://example.org";

fn start(url: &str, hs: &[&str], st: &Store) -> Result<Session, Error> {
    Session::start(&origin(url), Kind::Server, &chals(hs), st, CNONCE, &lim())
}

#[test]
fn the_strongest_scheme_wins() {
    let st = store_for(O, REALM);
    let basic = format!("Basic realm=\"{REALM}\"");
    let md5 = digest_header("MD5");
    let sha = digest_header("SHA-256");
    for order in [
        [&basic, &md5, &sha],
        [&sha, &md5, &basic],
        [&md5, &basic, &sha],
    ] {
        let hs: Vec<&str> = order.iter().map(|s| s.as_str()).collect();
        assert_eq!(
            start(O, &hs, &st).unwrap().scheme(),
            Scheme::Digest("SHA-256")
        );
        // Also all in one header.
        let one = hs.join(", ");
        assert_eq!(
            start(O, &[&one], &st).unwrap().scheme(),
            Scheme::Digest("SHA-256")
        );
    }
    let s = start(O, &[&basic, &md5], &st).unwrap();
    assert_eq!(s.scheme(), Scheme::Digest("MD5"));
    assert_eq!(start(O, &[&basic], &st).unwrap().scheme(), Scheme::Basic);
    // No algorithm means MD5.
    let plain = format!("Digest realm=\"{REALM}\", nonce=\"n\", qop=auth");
    assert_eq!(
        start(O, &[&plain, &basic], &st).unwrap().scheme(),
        Scheme::Digest("MD5")
    );
    // SHA-256-sess is SHA-256.
    let sess = digest_header("SHA-256-sess");
    assert_eq!(
        start(O, &[&md5, &sess], &st).unwrap().scheme(),
        Scheme::Digest("SHA-256-sess")
    );
}

#[test]
fn basic_is_never_taken_when_digest_is_there() {
    let st = store_for(O, REALM);
    let basic = format!("Basic realm=\"{REALM}\"");
    // A Digest challenge we cannot answer: an error, not Basic.
    let no_auth = format!("Digest realm=\"{REALM}\", nonce=\"n\", qop=\"auth-int\"");
    assert_eq!(
        start(O, &[&basic, &no_auth], &st).err(),
        Some(Error::UnknownQop)
    );
    let other = format!("Digest realm=\"{REALM}\", nonce=\"n\", qop=auth, algorithm=SHA-512-256");
    assert_eq!(
        start(O, &[&basic, &other], &st).err(),
        Some(Error::UnknownAlgorithm)
    );
    // But a weaker Digest we can answer is taken over Basic.
    let md5 = digest_header("MD5");
    assert_eq!(
        start(O, &[&basic, &other, &md5], &st).unwrap().scheme(),
        Scheme::Digest("MD5")
    );
}

#[test]
fn basic_needs_https_except_on_loopback() {
    for url in [
        "http://example.org",
        "http://192.0.2.7:8080",
        "http://127.0.0.1.example.org",
    ] {
        let st = store_for(url, REALM);
        let basic = format!("Basic realm=\"{REALM}\"");
        assert_eq!(
            start(url, &[&basic], &st).err(),
            Some(Error::NeedsHttps),
            "{url}"
        );
        // Digest is fine over http.
        assert!(start(url, &[&digest_header("SHA-256")], &st).is_ok());
        // And Digest is chosen when both are offered.
        let both = [basic.as_str(), &digest_header("MD5")].join(", ");
        assert_eq!(
            start(url, &[&both], &st).unwrap().scheme(),
            Scheme::Digest("MD5")
        );
    }
    for url in [
        "http://127.0.0.1:631",
        "http://127.9.9.9",
        "http://[::1]:8008",
        "http://127.255.255.254",
        "http://[0:0:0:0:0:0:0:1]",
    ] {
        let st = store_for(url, REALM);
        let basic = format!("Basic realm=\"{REALM}\"");
        let mut s = start(url, &[&basic], &st).unwrap();
        assert!(s.authorize(&origin(url), "GET", "/").is_ok(), "{url}");
    }
    // The same for Bearer.
    let o = origin("http://example.org");
    let mut st = Store::new();
    st.add(&o, "", Cred::token("abc"));
    let c = chals(&["Bearer"]);
    assert_eq!(
        Session::start(&o, Kind::Server, &c, &st, CNONCE, &lim()).err(),
        Some(Error::NeedsHttps)
    );
}

#[test]
fn stale_nonce_retries_once_with_the_same_credentials() {
    let o = origin(O);
    let mut s = digest_session(O, &digest_header("SHA-256"));
    s.authorize(&o, "GET", "/dir/index.html").unwrap();
    let stale = format!(
        "Digest realm=\"{REALM}\", qop=auth, algorithm=SHA-256, nonce=\"newnonce123456\", stale=TRUE"
    );
    assert_eq!(s.next(401, &[&stale], "freshcnonce0001"), Ok(Next::Retry));
    let h = s.authorize(&o, "GET", "/dir/index.html").unwrap();
    assert!(h.value().contains("nonce=\"newnonce123456\"") && h.value().contains("nc=00000001"));
    assert!(h.value().contains("cnonce=\"freshcnonce0001\""));
    assert_eq!(
        response_of(h.value()),
        "71459cdee470b704569772de828b59f3191923a060bdcc3fa7844c62a95739e6"
    );
    // A second stale in a row is a refusal: no loop.
    assert_eq!(
        s.next(401, &[&stale], "freshcnonce0002"),
        Ok(Next::Rejected)
    );
    // Success clears it.
    assert_eq!(s.next(200, &[], CNONCE), Ok(Next::Done));
    assert_eq!(s.next(401, &[&stale], "freshcnonce0003"), Ok(Next::Retry));
}

#[test]
fn a_challenge_that_is_not_stale_is_a_refusal() {
    let mut s = digest_session(O, &digest_header("SHA-256"));
    let fresh = format!("Digest realm=\"{REALM}\", qop=auth, algorithm=SHA-256, nonce=\"another\"");
    assert_eq!(s.next(401, &[&fresh], CNONCE), Ok(Next::Rejected));
    let no = format!("{fresh}, stale=false");
    assert_eq!(s.next(401, &[&no], CNONCE), Ok(Next::Rejected));
    // Another realm, another scheme, a different algorithm: not ours.
    let other = "Digest realm=\"elsewhere\", qop=auth, algorithm=SHA-256, nonce=\"n\", stale=true";
    assert_eq!(s.next(401, &[other], CNONCE), Ok(Next::Rejected));
    let md5 = format!("Digest realm=\"{REALM}\", qop=auth, algorithm=MD5, nonce=\"n\", stale=true");
    assert_eq!(s.next(401, &[&md5], CNONCE), Ok(Next::Rejected));
    assert_eq!(
        s.next(401, &["Basic realm=\"x\""], CNONCE),
        Ok(Next::Rejected)
    );
    assert_eq!(s.next(401, &[], CNONCE), Ok(Next::Rejected));
    // Basic and Bearer never retry.
    let st = store_for(O, REALM);
    let mut b = start(O, &[&format!("Basic realm=\"{REALM}\"")], &st).unwrap();
    assert_eq!(
        b.next(
            401,
            &[&format!("Basic realm=\"{REALM}\", stale=true")],
            CNONCE
        ),
        Ok(Next::Rejected)
    );
    // A 403 or 500 is not a challenge.
    assert_eq!(s.next(403, &[], CNONCE), Ok(Next::Done));
}

#[test]
fn credentials_are_found_only_in_their_own_space() {
    let a = origin("https://a.example");
    let mut st = Store::new();
    st.add(&a, "files", Cred::password("u1", "p1"));
    st.add(&a, "admin", Cred::password("u2", "p2"));
    assert!(st.find(&a, "files").is_some());
    assert!(st.find(&a, "Files").is_none());
    assert!(st.find(&a, "").is_none());
    for other in [
        "https://b.example",
        "http://a.example",
        "https://a.example:8443",
        "https://a.example.evil",
    ] {
        assert!(st.find(&origin(other), "files").is_none(), "{other}");
        let c = chals(&["Digest realm=\"files\", nonce=\"n\", qop=auth"]);
        assert_eq!(
            Session::start(&origin(other), Kind::Server, &c, &st, CNONCE, &lim()).err(),
            Some(Error::NoCredentials)
        );
    }
    // Each realm gets its own.
    let c = chals(&["Basic realm=\"admin\""]);
    let mut s = Session::start(&a, Kind::Server, &c, &st, CNONCE, &lim()).unwrap();
    assert_eq!(
        s.authorize(&a, "GET", "/").unwrap().value(),
        "Basic dTI6cDI="
    );
    // Replacing and removing.
    st.add(&a, "admin", Cred::password("u3", "p3"));
    assert_eq!(st.len(), 2);
    assert!(st.remove(&a, "admin") && !st.remove(&a, "admin"));
    assert_eq!(st.len(), 1);
    // Default ports and case do not make another space.
    assert_eq!(origin("HTTPS://A.Example:443/x"), a);
}

#[test]
fn credentials_do_not_follow_a_redirect() {
    let a = origin(O);
    let mut s = digest_session(O, &digest_header("SHA-256"));
    for to in [
        "https://evil.example",
        "http://example.org",
        "https://example.org:8443",
        "https://sub.example.org",
    ] {
        let to = origin(to);
        assert!(!a.keeps_credentials_to(&to));
        assert_eq!(s.authorize(&to, "GET", "/").err(), Some(Error::OtherOrigin));
    }
    assert!(a.keeps_credentials_to(&origin("https://example.org:443/other/path")));
    assert!(
        s.authorize(&origin("https://example.org/other"), "GET", "/other")
            .is_ok()
    );
    // Basic over https, redirected to http: a downgrade.
    let st = store_for(O, "r");
    let mut b = start(O, &["Basic realm=\"r\""], &st).unwrap();
    assert_eq!(
        b.authorize(&origin("http://example.org"), "GET", "/").err(),
        Some(Error::OtherOrigin)
    );
}

#[test]
fn authentication_info_is_checked() {
    let o = origin(O);
    for (alg, rsp) in [
        (
            "SHA-256",
            "86d3b25618d41854ca5039a5d7e53ff6355d5134a9b1fb088a78ac3c462195a0",
        ),
        ("MD5", "9b712497bc9f91499fbcca1dfc5f09a5"),
    ] {
        let mut s = digest_session(O, &digest_header(alg));
        s.authorize(&o, "GET", "/dir/index.html").unwrap();
        let ok = format!("qop=auth, rspauth=\"{rsp}\", cnonce=\"{CNONCE}\", nc=00000001");
        assert_eq!(s.check_info(&ok), Ok(()), "{alg}");
        assert_eq!(
            s.check_info(&ok.to_uppercase().replace("QOP=AUTH", "qop=auth"))
                .err(),
            Some(Error::BadRspauth)
        ); // cnonce case differs
        let mut bad = rsp.to_string();
        bad.replace_range(0..1, if rsp.starts_with('0') { "1" } else { "0" });
        assert_eq!(
            s.check_info(&format!("rspauth=\"{bad}\"")),
            Err(Error::BadRspauth)
        );
        // Fields that do not match our request.
        for h in [
            format!("rspauth=\"{rsp}\", nc=00000002"),
            format!("rspauth=\"{rsp}\", cnonce=\"other\""),
            format!("rspauth=\"{rsp}\", qop=auth-int"),
            "rspauth=\"\"".to_string(),
        ] {
            assert_eq!(s.check_info(&h), Err(Error::BadRspauth), "{h}");
        }
        // Without an rspauth there is nothing to check.
        assert_eq!(s.check_info("qop=auth"), Ok(()));
    }
}

#[test]
fn rspauth_with_no_request_or_no_qop_is_refused() {
    let mut s = digest_session(O, &digest_header("SHA-256"));
    assert_eq!(s.check_info("rspauth=\"00\""), Err(Error::BadRspauth)); // nothing sent yet
    let hdr = format!("Digest realm=\"{REALM}\", nonce=\"{NONCE}\"");
    let mut s = digest_session(O, &hdr);
    s.authorize(&origin(O), "GET", "/").unwrap();
    assert_eq!(s.check_info("rspauth=\"00\""), Err(Error::BadRspauth));
}

#[test]
fn nextnonce_starts_a_new_count() {
    let o = origin(O);
    let mut s = digest_session(O, &digest_header("SHA-256"));
    s.authorize(&o, "GET", "/dir/index.html").unwrap();
    s.authorize(&o, "GET", "/dir/index.html").unwrap();
    s.check_info("nextnonce=\"newnonce123456\"").unwrap();
    let h = s.authorize(&o, "GET", "/dir/index.html").unwrap();
    assert!(h.value().contains("nonce=\"newnonce123456\"") && h.value().contains("nc=00000001"));
    assert_eq!(
        s.check_info(&format!("nextnonce=\"{}\"", "x".repeat(300))),
        Err(Error::BadInfo)
    );
    assert_eq!(s.check_info("nextnonce=\"\""), Err(Error::BadInfo));
}

#[test]
fn a_proxy_is_its_own_kind() {
    let o = origin("https://proxy.example:3128");
    let mut st = Store::new();
    st.add(&o, REALM, Cred::password("Mufasa", "Circle of Life"));
    let c = chals(&[&digest_header("SHA-256")]);
    let mut s = Session::start(&o, Kind::Proxy, &c, &st, CNONCE, &lim()).unwrap();
    assert_eq!(
        s.authorize(&o, "CONNECT", "example.org:443")
            .unwrap()
            .name(),
        "Proxy-Authorization"
    );
    // A 401 is not the proxy's challenge.
    assert_eq!(s.next(401, &[], CNONCE), Ok(Next::Done));
    assert_eq!(s.next(407, &[], CNONCE), Ok(Next::Rejected));
}

#[test]
fn names_that_are_not_ascii_or_need_escaping() {
    let o = origin(O);
    let mut st = Store::new();
    st.add(&o, REALM, Cred::password("J\u{fc}rgen \"J\" \\", "pw"));
    let c = chals(&[&digest_header("SHA-256")]);
    let mut s = Session::start(&o, Kind::Server, &c, &st, CNONCE, &lim()).unwrap();
    assert!(
        s.authorize(&o, "GET", "/")
            .unwrap()
            .value()
            .starts_with("Digest username*=UTF-8''J%C3%BCrgen%20%22J%22%20%5C, realm=")
    );
    let mut st = Store::new();
    st.add(&o, REALM, Cred::password("a\"b\\c", "pw"));
    let mut s = Session::start(&o, Kind::Server, &c, &st, CNONCE, &lim()).unwrap();
    assert!(
        s.authorize(&o, "GET", "/")
            .unwrap()
            .value()
            .starts_with("Digest username=\"a\\\"b\\\\c\", realm=")
    );
    // A realm with a quote is echoed escaped.
    let hdr = "Digest realm=\"say \\\"hi\\\"\", nonce=\"n\", qop=auth";
    let mut st = Store::new();
    st.add(&o, "say \"hi\"", Cred::password("u", "p"));
    let c = chals(&[hdr]);
    let mut s = Session::start(&o, Kind::Server, &c, &st, CNONCE, &lim()).unwrap();
    assert!(
        s.authorize(&o, "GET", "/")
            .unwrap()
            .value()
            .contains("realm=\"say \\\"hi\\\"\"")
    );
}

#[test]
fn realm_text_is_cleaned_before_it_is_shown() {
    let c = chals(&["Basic realm=\"Bank\u{202e}evil\u{200b}\u{feff}\u{fe0f}\u{e0100}ok\""]);
    assert_eq!(c[0].realm_display().unwrap(), "Bankevilok");
    assert!(c[0].realm().unwrap().contains('\u{202e}'));
    assert_eq!(clean("a\u{7}b\u{85}c"), "abc");
    assert_eq!(
        clean("a\u{fff0}b\u{fff8}c\u{e0000}d\u{e0fff}e\u{e0100}f"),
        "abcdef"
    );
    assert_eq!(clean(&"x".repeat(500)).len(), 100);
    assert_eq!(
        clean("caf\u{e9} \u{65e5}\u{672c}"),
        "caf\u{e9} \u{65e5}\u{672c}"
    );
}

#[test]
fn secrets_are_redacted_everywhere() {
    let o = origin(O);
    let st = store_for(O, REALM);
    let c = chals(&[&digest_header("SHA-256")]);
    let mut s = Session::start(&o, Kind::Server, &c, &st, CNONCE, &lim()).unwrap();
    let h: Header = s.authorize(&o, "GET", "/").unwrap();
    for text in [
        format!("{st:?}"),
        format!("{s:?}"),
        format!("{h:?}"),
        format!("{:?}", Secret::from_text("Circle of Life")),
        format!("{:?}", Cred::password("Mufasa", "Circle of Life")),
        format!("{:?}", Cred::token("Circle of Life")),
        format!("{:?}", h.clone()),
    ] {
        assert!(
            !text.contains("Circle") && !text.contains("Mufasa") && !text.contains(SHA256_RESPONSE),
            "{text}"
        );
    }
    // The Basic header is just as quiet.
    let mut st = Store::new();
    st.add(&o, "r", Cred::password("Aladdin", "open sesame"));
    let mut b = Session::start(
        &o,
        Kind::Server,
        &chals(&["Basic realm=\"r\""]),
        &st,
        CNONCE,
        &lim(),
    )
    .unwrap();
    let h = b.authorize(&o, "GET", "/").unwrap();
    assert!(!format!("{h:?}").contains("QWxh"));
    // Errors say what, not with what.
    let st = Store::new();
    let e = Session::start(
        &o,
        Kind::Server,
        &chals(&["Basic realm=\"r\""]),
        &st,
        CNONCE,
        &lim(),
    )
    .unwrap_err();
    assert_eq!(e, Error::NoCredentials);
}

#[test]
fn secret_basics() {
    let s = Secret::new(b"abc");
    assert!(s.ct_eq(b"abc") && !s.ct_eq(b"abd") && !s.ct_eq(b"ab"));
    assert_eq!((s.len(), s.is_empty()), (3, false));
    assert_eq!(s.clone().expose(), b"abc");
    let _ = Origin::parse("https://x").unwrap();
}

#[test]
fn a_stale_retry_takes_the_challenge_of_our_algorithm() {
    let o = origin(O);
    let mut s = digest_session(O, &digest_header("SHA-256"));
    s.authorize(&o, "GET", "/dir/index.html").unwrap();
    // MD5 first, with a nonce we must not take; ours second.
    let md5 = format!(
        "Digest realm=\"{REALM}\", qop=auth, algorithm=MD5, nonce=\"md5nonce\", stale=true"
    );
    let sha = format!(
        "Digest realm=\"{REALM}\", qop=auth, algorithm=SHA-256, nonce=\"newnonce123456\", stale=true"
    );
    assert_eq!(
        s.next(401, &[&md5, &sha], "freshcnonce0001"),
        Ok(Next::Retry)
    );
    let h = s.authorize(&o, "GET", "/dir/index.html").unwrap();
    assert!(
        h.value().contains("nonce=\"newnonce123456\"") && h.value().contains("algorithm=SHA-256")
    );
    assert_eq!(
        response_of(h.value()),
        "71459cdee470b704569772de828b59f3191923a060bdcc3fa7844c62a95739e6"
    );
    // Only the other algorithm offered: not ours.
    let mut s = digest_session(O, &digest_header("SHA-256"));
    assert_eq!(s.next(401, &[&md5], CNONCE), Ok(Next::Rejected));
}

#[test]
fn the_count_restarts_only_for_a_new_nonce() {
    let o = origin(O);
    let mut s = digest_session(O, &digest_header("SHA-256"));
    s.authorize(&o, "GET", "/").unwrap();
    s.authorize(&o, "GET", "/").unwrap();
    // The same nonce again (nextnonce or stale): the count goes on.
    s.check_info(&format!("nextnonce=\"{NONCE}\"")).unwrap();
    assert!(
        s.authorize(&o, "GET", "/")
            .unwrap()
            .value()
            .contains("nc=00000003")
    );
    let same = format!(
        "Digest realm=\"{REALM}\", qop=auth, algorithm=SHA-256, nonce=\"{NONCE}\", stale=true"
    );
    assert_eq!(s.next(401, &[&same], "freshcnonce0001"), Ok(Next::Retry));
    assert!(
        s.authorize(&o, "GET", "/")
            .unwrap()
            .value()
            .contains("nc=00000004")
    );
}

#[test]
fn nextnonce_keeps_the_sess_ha1() {
    let o = origin(O);
    let mut s = digest_session(O, &digest_header("SHA-256-sess"));
    s.authorize(&o, "GET", "/dir/index.html").unwrap();
    s.check_info("nextnonce=\"newnonce123456\"").unwrap();
    let h = s.authorize(&o, "GET", "/dir/index.html").unwrap();
    // H(HA1-of-the-first-nonce : newnonce : 1 : cnonce : auth : HA2).
    assert!(h.value().contains("nc=00000001") && h.value().contains("nonce=\"newnonce123456\""));
    assert_eq!(
        response_of(h.value()),
        "6e4b4a8f63c38499ac12e78b75db33d2dde36c6cd6197730b7bf3edeaf549696"
    );
}

#[test]
fn long_headers_grow_without_losing_the_value() {
    let o = origin(O);
    let mut s = digest_session(O, &digest_header("SHA-256"));
    let target = format!("/{}", "a".repeat(3000));
    let h = s.authorize(&o, "GET", &target).unwrap();
    assert!(h.value().len() > 3000 && h.value().contains(&format!("uri=\"{target}\"")));
    assert!(h.value().ends_with(&format!("opaque=\"{OPAQUE}\"")));
    let mut st = Store::new();
    st.add(
        &o,
        "r",
        Cred::password("u".repeat(500).as_str(), "p".repeat(500).as_str()),
    );
    let mut b = Session::start(
        &o,
        Kind::Server,
        &chals(&["Basic realm=\"r\""]),
        &st,
        CNONCE,
        &lim(),
    )
    .unwrap();
    let h = b.authorize(&o, "GET", "/").unwrap();
    assert_eq!(h.value().len(), 6 + (1001usize).div_ceil(3) * 4);
}
