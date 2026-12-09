//! MIME types: parse and serialise vectors.

use kaisniff::{Error, Limits, Mime};

fn l() -> Limits {
    Limits::default()
}

fn parse(s: &str) -> Mime {
    Mime::parse(s.as_bytes(), &l()).unwrap()
}

fn out(s: &str) -> String {
    String::from_utf8(parse(s).serialize()).unwrap()
}

fn params(m: &Mime) -> Vec<(&str, &[u8])> {
    m.params()
        .iter()
        .map(|p| (p.name.as_str(), p.value.as_slice()))
        .collect()
}

#[test]
fn essence_and_parameters() {
    let m = parse("text/html;charset=gbk");
    assert_eq!(
        (m.type_(), m.subtype(), m.essence().as_str()),
        ("text", "html", "text/html")
    );
    assert_eq!(m.param("charset"), Some(&b"gbk"[..]));
    assert_eq!(m.dropped, 0);
    // Case: type, subtype and names fold; values do not.
    let m = parse("TEXT/HTML; Charset=\"UTF-8\"");
    assert_eq!(m.essence(), "text/html");
    assert_eq!(params(&m), [("charset", &b"UTF-8"[..])]);
    // White space around the whole, before the `;` and after it.
    let m = parse(" \t\r\n text/html \t ;   charset=x  ;  b = y\n");
    assert_eq!(m.essence(), "text/html");
    assert_eq!(params(&m), [("charset", &b"x"[..])]);
    // `b = y`: a name of `b ` is not a token, so it is dropped.
    assert_eq!(m.dropped, 1);
    // Order is kept.
    let m = parse("a/b;z=1;y=2;x=3");
    assert_eq!(
        m.params()
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>(),
        ["z", "y", "x"]
    );
}

#[test]
fn quoted_strings() {
    let m = parse(r#"text/x;a="b\"c\\d";e="f;g";h="i=j""#);
    assert_eq!(
        params(&m),
        [("a", &b"b\"c\\d"[..]), ("e", b"f;g"), ("h", b"i=j")]
    );
    // An unterminated quote keeps what it has, and a lone backslash at the end
    // is a backslash.
    assert_eq!(params(&parse("a/b;c=\"x")), [("c", &b"x"[..])]);
    assert_eq!(params(&parse("a/b;c=\"x\\")), [("c", &b"x\\"[..])]);
    // What follows the closing quote, up to the next `;`, is ignored.
    let m = parse("a/b;c=\"x\"junk;d=e");
    assert_eq!(params(&m), [("c", &b"x"[..]), ("d", b"e")]);
    // An empty quoted value is kept; an empty bare one is not.
    assert_eq!(params(&parse("a/b;c=\"\"")), [("c", &b""[..])]);
    assert_eq!(parse("a/b;c=").dropped, 1);
    assert!(parse("a/b;c=").params().is_empty());
    // Spaces and tabs inside a bare value stay; trailing ones go.
    assert_eq!(params(&parse("a/b;c=x y \t")), [("c", &b"x y"[..])]);
}

#[test]
fn dropped_parameters() {
    // A repeat of a name: the first stays.
    let m = parse("a/b;c=1;C=2;c=3");
    assert_eq!(params(&m), [("c", &b"1"[..])]);
    assert_eq!(m.dropped, 2);
    for (src, dropped) in [
        ("a/b;c", 1),
        ("a/b;;", 0),
        ("a/b;=x", 1),
        ("a/b;c d=e", 1),
        ("a/b;c=\x01", 1),
        ("a/b;c=\x7f", 1),
        ("a/b;c=\"\x00\"", 1),
        ("a/b;c(=d", 1),
        ("a/b; ;c=d", 0),
    ] {
        let m = parse(src);
        assert_eq!(m.dropped, dropped, "{src:?}");
        assert!(m.params().iter().all(|p| p.name != "c d"), "{src:?}");
    }
    assert_eq!(parse("a/b;c=\x01;d=e").params().len(), 1);
    // A tab is allowed in a value; so are bytes from 0x80 up.
    assert_eq!(params(&parse("a/b;c=\"x\ty\"")), [("c", &b"x\ty"[..])]);
    let m = Mime::parse(b"a/b;c=\xe9\xff", &l()).unwrap();
    assert_eq!(m.param("c"), Some(&b"\xe9\xff"[..]));
}

#[test]
fn serialising() {
    assert_eq!(out("text/html;charset=gbk"), "text/html;charset=gbk");
    assert_eq!(out("TEXT/Html ; CHARSET = x"), "text/html");
    assert_eq!(out(r#"text/x;a="b\"c\\d""#), r#"text/x;a="b\"c\\d""#);
    assert_eq!(out("a/b;c=\"\""), "a/b;c=\"\"");
    assert_eq!(out("a/b;c=x y"), "a/b;c=\"x y\"");
    assert_eq!(out("a/b;c=\"x;y\""), "a/b;c=\"x;y\"");
    assert_eq!(out("a/b;c=1;c=2"), "a/b;c=1");
    assert_eq!(out("a/b"), "a/b");
    // Token bytes need no quotes.
    assert_eq!(out("a/b;c=!#$%&'*+-.^_`|~"), "a/b;c=!#$%&'*+-.^_`|~");
    // Bytes above 0x7f are written as they are, quoted.
    let m = Mime::parse(b"a/b;c=\xe9", &l()).unwrap();
    assert_eq!(m.serialize(), b"a/b;c=\"\xe9\"");
    // What is written reads back the same.
    for src in [
        "text/html;charset=gbk",
        r#"a/b;c="\"\\";d=" ";e="""#,
        "multipart/form-data; boundary=----x; charset=\"a;b\"",
        "a/b;c=\"\t\"",
    ] {
        let m = parse(src);
        let again = Mime::parse(&m.serialize(), &l()).unwrap();
        assert_eq!(
            (m.essence(), m.params()),
            (again.essence(), again.params()),
            "{src}"
        );
        assert_eq!(again.dropped, 0);
    }
}

#[test]
fn essences_that_fail() {
    let cases: &[(&[u8], Error)] = &[
        (b"", Error::Empty),
        (b"  \t\r\n ", Error::Empty),
        (b"text", Error::NoSlash),
        (b";a/b", Error::BadType),
        (b"/html", Error::BadType),
        (b"te xt/html", Error::BadType),
        (b"te(xt/html", Error::BadType),
        (b"t\xc3\xa9/html", Error::BadType),
        (b"t\0/html", Error::BadType),
        (b"t\x01/html", Error::BadType),
        (b"\"text\"/html", Error::BadType),
        (b"text/", Error::BadSubtype),
        (b"text/;a=b", Error::BadSubtype),
        (b"text/ht ml", Error::BadSubtype),
        (b"text/html/x", Error::BadSubtype),
        (b"text/h\xe9", Error::BadSubtype),
        (b"text/h\0", Error::BadSubtype),
        (b"text/@", Error::BadSubtype),
    ];
    for (src, want) in cases {
        assert_eq!(Mime::parse(src, &l()), Err(*want), "{src:?}");
    }
}

#[test]
fn ceilings() {
    let tight = Limits {
        max_mime: 16,
        ..l()
    };
    assert!(
        Mime::parse(
            &[b'a'; 7]
                .iter()
                .chain(b"/")
                .chain(&[b'b'; 8])
                .copied()
                .collect::<Vec<_>>(),
            &tight
        )
        .is_ok()
    );
    assert_eq!(
        Mime::parse(b"aaaaaaaa/bbbbbbbbb", &tight),
        Err(Error::TooLong)
    );
    // A value past the cap is read as far as the cap when a `;` ends the
    // subtype inside it, or only white space follows, and what is cut is said
    // so. Padding and then more, with no `;`, does not parse as a whole.
    let m = Mime::parse(b"a/b                 ", &tight).unwrap();
    assert_eq!((m.essence().as_str(), m.truncated), ("a/b", true));
    assert_eq!(
        Mime::parse(b"a/b                 x", &tight),
        Err(Error::TooLong)
    );
    let m = Mime::parse(b"a/b;                ", &tight).unwrap();
    assert_eq!((m.essence().as_str(), m.truncated), ("a/b", true));
    assert!(!Mime::parse(b"a/b", &tight).unwrap().truncated);
    let m = Mime::parse(b"a/b;c=1;d=2;e=3;ffffffff=4", &tight).unwrap();
    assert!(m.truncated);
    assert_eq!(m.param("c"), Some(&b"1"[..]));
    // Leading white space is not counted against it.
    let padded = format!("{}text/plain", " ".repeat(5000));
    let m = Mime::parse(padded.as_bytes(), &l()).unwrap();
    assert_eq!((m.essence().as_str(), m.truncated), ("text/plain", false));
    // Only a type that does not fit, or whose subtype runs past the cut, is
    // `TooLong`.
    let long = format!("{}/b", "a".repeat(4100));
    assert_eq!(Mime::parse(long.as_bytes(), &l()), Err(Error::TooLong));
    // Parameters past the cap are dropped and counted, not an error.
    let few = Limits {
        max_params: 3,
        ..l()
    };
    assert_eq!(Mime::parse(b"a/b;c=1;d=2;e=3", &few).unwrap().dropped, 0);
    let m = Mime::parse(b"a/b;c=1;d=2;e=3;f=4;g=5", &few).unwrap();
    assert_eq!((m.params().len(), m.dropped), (3, 2));
    // Repeats and bad ones do not count toward it.
    let m = Mime::parse(b"a/b;c=1;c=2;c=3;c=4;c=5;;;;", &few).unwrap();
    assert_eq!((m.params().len(), m.dropped), (1, 4));
}

#[test]
fn predicates() {
    for (s, xml, html, image, av) in [
        ("text/xml", true, false, false, false),
        ("application/xml", true, false, false, false),
        ("application/atom+xml", true, false, false, false),
        ("image/svg+xml", true, false, true, false),
        ("text/html;charset=x", false, true, false, false),
        ("TEXT/HTML", false, true, false, false),
        ("image/png", false, false, true, false),
        ("audio/mpeg", false, false, false, true),
        ("video/mp4", false, false, false, true),
        ("application/ogg", false, false, false, true),
        ("application/oggx", false, false, false, false),
        ("text/plain", false, false, false, false),
    ] {
        let m = parse(s);
        assert_eq!(
            (m.is_xml(), m.is_html(), m.is_image(), m.is_audio_or_video()),
            (xml, html, image, av),
            "{s}"
        );
    }
}

#[test]
fn a_cut_is_refused_only_when_the_subtype_runs_past_it() {
    let max = l().max_mime;
    let pad = |n: usize| " ".repeat(n);
    // The case: padding then another byte, no `;` inside the cut. The whole
    // value fails (the subtype would hold spaces), so the cut must not succeed.
    let v = format!("text/html{}x", pad(5000));
    assert_eq!(Mime::parse(v.as_bytes(), &l()), Err(Error::TooLong));
    // Without the `x`, only white space follows: the type, cut.
    let m = Mime::parse(v.trim_end_matches('x').as_bytes(), &l()).unwrap();
    assert_eq!((m.essence().as_str(), m.truncated), ("text/html", true));
    // White space and then a `;` is the standard's type and parameters.
    let v = format!("text/html{};charset=utf-8", pad(5000));
    let m = Mime::parse(v.as_bytes(), &l()).unwrap();
    assert_eq!((m.essence().as_str(), m.truncated), ("text/html", true));
    // The `;` before, at and after the end of the cut: the type is kept.
    for at in [max - 2, max - 1, max, max + 1, max + 100] {
        let mut v = String::from("text/html");
        v.push_str(&pad(at - v.len()));
        v.push(';');
        v.push_str(&pad(10));
        v.push_str("x=y");
        let m = Mime::parse(v.as_bytes(), &l()).unwrap();
        assert_eq!(
            (m.essence().as_str(), m.truncated),
            ("text/html", true),
            "{at}"
        );
    }
    // Any other byte first past the cut, tab, CR and LF padding too, refuses.
    for w in [' ', '\t', '\r', '\n'] {
        for tail in ["x", "x;a=b", "/", "="] {
            let v = format!("text/html{}{tail}", w.to_string().repeat(5000));
            assert_eq!(
                Mime::parse(v.as_bytes(), &l()),
                Err(Error::TooLong),
                "{w:?} {tail}"
            );
        }
    }
    // A long parameter tail after an early `;` still keeps the type.
    let v = format!("text/html;charset=utf-8;x={}", "a".repeat(9000));
    let m = Mime::parse(v.as_bytes(), &l()).unwrap();
    assert_eq!(m.essence().as_str(), "text/html");
    assert_eq!(m.param("charset"), Some(&b"utf-8"[..]));
    assert!(m.truncated);
    // And a short one is not touched.
    let m = Mime::parse(format!("text/html{}", pad(100)).as_bytes(), &l()).unwrap();
    assert_eq!((m.essence().as_str(), m.truncated), ("text/html", false));
}

#[test]
fn a_too_long_content_type_is_not_scriptable_in_sniff() {
    use kaisniff::{Verdict, sniff};
    let html = b"<!DOCTYPE html><script>alert(1)</script>";
    let ct = format!("text/html{}x", " ".repeat(5000));
    // The value is `TooLong` (its subtype runs past the cut), which `classify`
    // answers with an unknown type that is not searched for script. (A value
    // that merely does not parse is another arm, and is scriptable.)
    let plain = sniff(html, Some(b"text/html"), false, &l());
    assert!(matches!(&plain, Verdict::Supplied(m) if m.essence() == "text/html"));
    for nosniff in [false, true] {
        let v = sniff(html, Some(ct.as_bytes()), nosniff, &l());
        assert!(
            matches!(v, Verdict::Sniffed(t) if t != "text/html"),
            "{nosniff} {v:?}"
        );
    }
}
