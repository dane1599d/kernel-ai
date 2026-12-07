//! The examples of the RFCs, byte for byte.
mod common;
use common::*;
use kaiauth::{Cred, Error, Kind, Limits, Origin, Scheme, Session, Store, md5, parse_challenges};

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[test]
fn md5_rfc_1321_suite() {
    for (m, d) in [
        ("", "d41d8cd98f00b204e9800998ecf8427e"),
        ("a", "0cc175b9c0f1b6a831c399e269772661"),
        ("abc", "900150983cd24fb0d6963f7d28e17f72"),
        ("message digest", "f96b697d7cb7938d525a2f31aaf161d0"),
        (
            "abcdefghijklmnopqrstuvwxyz",
            "c3fcd3d76192e4007dfb496cca67e13b",
        ),
        (
            "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
            "d174ab98d277d9f5a5611c2c9f419d9f",
        ),
        (
            "12345678901234567890123456789012345678901234567890123456789012345678901234567890",
            "57edf4a22be3c955ac49da2e2107b67a",
        ),
    ] {
        assert_eq!(hex(&md5(m.as_bytes())), d, "{m}");
    }
}

#[test]
fn md5_every_length_around_the_blocks_and_in_pieces() {
    // Known: a million `a`.
    let mut h = kaiauth::Md5::new();
    for _ in 0..1000 {
        h.update(&[b'a'; 1000]);
    }
    assert_eq!(hex(&h.finish()), "7707d6ae4e027c70eea2a935c2296f21");
    // Cut at every place, the digest is the same.
    let data: Vec<u8> = (0..300u32).map(|i| (i * 7 + 3) as u8).collect();
    for n in [
        0, 1, 54, 55, 56, 57, 63, 64, 65, 119, 120, 127, 128, 129, 300,
    ] {
        let whole = md5(&data[..n]);
        for cut in 0..=n.min(70) {
            let mut h = kaiauth::Md5::new();
            h.update(&data[..cut]);
            h.update(&data[cut..n]);
            assert_eq!(h.finish(), whole, "{n} {cut}");
        }
    }
}

#[test]
fn rfc_7616_sha256_byte_for_byte() {
    let mut s = digest_session("https://example.org", &digest_header("SHA-256"));
    assert_eq!(s.scheme(), Scheme::Digest("SHA-256"));
    let h = s
        .authorize(&origin("https://example.org"), "GET", "/dir/index.html")
        .unwrap();
    assert_eq!(h.name(), "Authorization");
    assert_eq!(
        h.value(),
        format!(
            "Digest username=\"Mufasa\", realm=\"{REALM}\", uri=\"/dir/index.html\", algorithm=SHA-256, \
             nonce=\"{NONCE}\", nc=00000001, cnonce=\"{CNONCE}\", qop=auth, response=\"{SHA256_RESPONSE}\", \
             opaque=\"{OPAQUE}\""
        )
    );
}

#[test]
fn rfc_7616_md5_byte_for_byte() {
    let mut s = digest_session("https://example.org", &digest_header("MD5"));
    let h = s
        .authorize(&origin("https://example.org"), "GET", "/dir/index.html")
        .unwrap();
    assert_eq!(
        h.value(),
        format!(
            "Digest username=\"Mufasa\", realm=\"{REALM}\", uri=\"/dir/index.html\", algorithm=MD5, \
             nonce=\"{NONCE}\", nc=00000001, cnonce=\"{CNONCE}\", qop=auth, response=\"{MD5_RESPONSE}\", \
             opaque=\"{OPAQUE}\""
        )
    );
}

#[test]
fn sess_and_legacy_variants_by_hand() {
    let o = origin("https://example.org");
    let mut s = digest_session("https://example.org", &digest_header("SHA-256-sess"));
    let h = s.authorize(&o, "GET", "/dir/index.html").unwrap();
    assert_eq!(
        response_of(h.value()),
        "2fd51b3a77ad75bad6afad6003e818d767133c46d9e2749e7f5232ae1ea3efd7"
    );
    let mut s = digest_session("https://example.org", &digest_header("MD5-sess"));
    let h = s.authorize(&o, "GET", "/dir/index.html").unwrap();
    assert_eq!(response_of(h.value()), "e783283f46242139c486a698fec7211d");
    // RFC 2069 style: no qop, no nc, no cnonce.
    let hdr = format!("Digest realm=\"{REALM}\", nonce=\"{NONCE}\"");
    let mut s = digest_session("https://example.org", &hdr);
    let h = s.authorize(&o, "GET", "/dir/index.html").unwrap();
    assert_eq!(response_of(h.value()), "7b2cc3b30e75b4777ea31027084363fd");
    assert!(!h.value().contains("nc=") && !h.value().contains("cnonce"));
}

#[test]
fn the_nonce_count_goes_up() {
    let o = origin("https://example.org");
    let mut s = digest_session("https://example.org", &digest_header("SHA-256"));
    s.authorize(&o, "GET", "/dir/index.html").unwrap();
    let h = s.authorize(&o, "GET", "/dir/index.html").unwrap();
    assert!(h.value().contains("nc=00000002"));
    assert_eq!(
        response_of(h.value()),
        "8c8db27f49ff1c202f9fb49fa9d2e9eabf078dcc93db40dfd6527010091d1c8e"
    );
}

#[test]
fn userhash_hides_the_name() {
    let hdr = format!("{}, userhash=true", digest_header("SHA-256"));
    let mut s = digest_session("https://example.org", &hdr);
    let h = s
        .authorize(&origin("https://example.org"), "GET", "/dir/index.html")
        .unwrap();
    assert!(h.value().starts_with(
        "Digest username=\"a947aad205e80e429958a387394944c6b496301e79f89d35a4cc23b6ee12b5b6\""
    ));
    assert!(h.value().ends_with(", userhash=true"));
    assert!(!h.value().contains("Mufasa"));
    assert_eq!(response_of(h.value()), SHA256_RESPONSE);
}

#[test]
fn rfc_7617_basic_examples() {
    let o = origin("https://example.org");
    let mut st = Store::new();
    st.add(&o, "WallyWorld", Cred::password("Aladdin", "open sesame"));
    let c = chals(&["Basic realm=\"WallyWorld\""]);
    let mut s = Session::start(&o, Kind::Server, &c, &st, CNONCE, &lim()).unwrap();
    assert_eq!(
        s.authorize(&o, "GET", "/").unwrap().value(),
        "Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ=="
    );
    // The UTF-8 example: test:123£ (charset="UTF-8").
    let mut st = Store::new();
    st.add(&o, "foo", Cred::password("test", "123\u{a3}"));
    let c = chals(&["Basic realm=\"foo\", charset=\"UTF-8\""]);
    let mut s = Session::start(&o, Kind::Server, &c, &st, CNONCE, &lim()).unwrap();
    assert_eq!(
        s.authorize(&o, "GET", "/").unwrap().value(),
        "Basic dGVzdDoxMjPCow=="
    );
}

#[test]
fn bearer_token() {
    let o = origin("https://api.example.org");
    let mut st = Store::new();
    st.add(&o, "example", Cred::token("mF_9.B5f-4.1JqM"));
    let c = chals(&[
        "Bearer realm=\"example\", error=\"invalid_token\", error_description=\"expired\"",
    ]);
    let mut s = Session::start(&o, Kind::Server, &c, &st, CNONCE, &lim()).unwrap();
    assert_eq!(s.scheme(), Scheme::Bearer);
    assert_eq!(
        s.authorize(&o, "GET", "/x").unwrap().value(),
        "Bearer mF_9.B5f-4.1JqM"
    );
    assert_eq!(c[0].param("error"), Some("invalid_token"));
    assert_eq!(c[0].param("error_description"), Some("expired"));
    // No realm at all is allowed for Bearer: the realm is "".
    let mut st = Store::new();
    st.add(&o, "", Cred::token("abc=="));
    let c = chals(&["Bearer"]);
    assert!(Session::start(&o, Kind::Server, &c, &st, CNONCE, &lim()).is_ok());
}

#[test]
fn rfc_9110_parsing_examples() {
    // Section 11.6.1's example: a scheme with a quoted-pair, and another.
    let c = chals(&[
        "Newauth realm=\"apps\", type=1, title=\"Login to \\\"apps\\\"\", Basic realm=\"simple\"",
    ]);
    assert_eq!(c.len(), 2);
    assert_eq!(c[0].scheme(), "newauth");
    assert_eq!(c[0].param("realm"), Some("apps"));
    assert_eq!(c[0].param("type"), Some("1"));
    assert_eq!(c[0].param("title"), Some("Login to \"apps\""));
    assert_eq!(c[1].scheme(), "basic");
    // token68, with padding.
    let c = chals(&[
        "Negotiate YIIB+wYGKwYBBQUCoIIB7zCCAeug==",
        "Basic realm=\"x\"",
    ]);
    assert_eq!(c[0].token68(), Some("YIIB+wYGKwYBBQUCoIIB7zCCAeug=="));
    assert!(c[0].params().is_empty());
    assert_eq!(c[1].realm(), Some("x"));
    // A scheme with nothing after it, spaces around the equals, empty list items.
    let c = chals(&["Negotiate, Digest realm = \"a\" ,, qop=auth , Basic realm=b"]);
    assert_eq!(c.len(), 3);
    assert_eq!(c[0].scheme(), "negotiate");
    assert_eq!(c[1].param("qop"), Some("auth"));
    assert_eq!(c[2].realm(), Some("b"));
    // Several headers.
    let c = chals(&[
        "Basic realm=\"a\"",
        "Digest realm=\"b\", nonce=\"n\"",
        "Bearer",
    ]);
    assert_eq!(
        c.iter().map(|c| c.scheme()).collect::<Vec<_>>(),
        ["basic", "digest", "bearer"]
    );
    // Scheme and names are case-insensitive.
    let c = chals(&["BASIC REALM=\"a\""]);
    assert_eq!(c[0].scheme(), "basic");
    assert_eq!(c[0].param("Realm"), Some("a"));
    // A comma inside a quoted string is not a separator.
    let c = chals(&["Digest realm=\"a, Basic realm=b\", nonce=n"]);
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].realm(), Some("a, Basic realm=b"));
}

#[test]
fn the_defaults_and_limits_are_what_the_docs_say() {
    let l = Limits::default();
    assert_eq!(
        (
            l.max_header,
            l.max_challenges,
            l.max_params,
            l.max_value,
            l.max_nonce
        ),
        (8192, 8, 16, 512, 256)
    );
    assert_eq!(parse_challenges(&[], &l).unwrap().len(), 0);
    let _ = (Error::BadChar, Origin::parse("https://a").unwrap());
}
