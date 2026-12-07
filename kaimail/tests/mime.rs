//! The RFC 5322 and MIME reader against the standards' own examples.

use kaimail::header::*;
use kaimail::mime::*;
use kaimail::text::*;
use kaimail::{Error, Limits};

fn lim() -> Limits {
    Limits::default()
}

fn addrs(s: &str) -> Vec<(Option<String>, String)> {
    parse_address_list(s, &lim())
        .unwrap()
        .into_iter()
        .map(|m| (m.name, format!("{}@{}", m.local, m.domain)))
        .collect()
}

#[test]
fn rfc_5322_appendix_a_addresses() {
    assert_eq!(
        addrs(r#""Joe Q. Public" <john.q.public@example.com>"#),
        [(
            Some("Joe Q. Public".into()),
            "john.q.public@example.com".into()
        )]
    );
    assert_eq!(
        addrs(r#"Mary Smith <mary@x.test>, jdoe@example.org, Who? <one@y.test>"#),
        [
            (Some("Mary Smith".into()), "mary@x.test".into()),
            (None, "jdoe@example.org".into()),
            (Some("Who?".into()), "one@y.test".into()),
        ]
    );
    assert_eq!(
        addrs(r#"<boss@nil.test>, "Giant; \"Big\" Box" <sysservices@example.net>"#),
        [
            (None, "boss@nil.test".into()),
            (
                Some(r#"Giant; "Big" Box"#.into()),
                "sysservices@example.net".into()
            ),
        ]
    );
    // A group, and an empty one.
    assert_eq!(
        addrs("A Group:Ed Jones <c@a.test>,joe@where.test,John <jdoe@one.test>;"),
        [
            (Some("Ed Jones".into()), "c@a.test".into()),
            (None, "joe@where.test".into()),
            (Some("John".into()), "jdoe@one.test".into()),
        ]
    );
    assert!(addrs("Undisclosed recipients:;").is_empty());
    assert_eq!(
        addrs("Pete(A nice \\) chap) <pete(his account)@silly.test(his host)>"),
        [(Some("Pete".into()), "pete@silly.test".into())]
    );
    assert_eq!(
        addrs(r#""quoted local"@example.com"#),
        [(None, "quoted local@example.com".into())]
    );
    assert_eq!(addrs("a@[192.0.2.1]"), [(None, "a@[192.0.2.1]".into())]);
    assert_eq!(
        addrs("<@route.test:user@real.test>"),
        [(None, "user@real.test".into())]
    );
    assert_eq!(addrs("  "), []);
}

#[test]
fn malformed_addresses_are_errors() {
    for bad in [
        "a",
        "a@",
        "@b",
        "a@b@c",
        "<a@b",
        "a@b>",
        "Name <>",
        "a@b.",
        "a@.b",
        "a..b@c",
        "\"unterminated@x",
        "(unclosed a@b",
        "g: a@b",
        "a b c",
        "a@b c@d",
    ] {
        assert!(parse_address_list(bad, &lim()).is_err(), "{bad:?}");
    }
}

#[test]
fn rfc_2047_examples() {
    let d = |s: &str| decode_words(s);
    assert_eq!(d("=?US-ASCII?Q?Keith_Moore?="), "Keith Moore");
    assert_eq!(
        d("=?ISO-8859-1?Q?Keld_J=F8rn_Simonsen?="),
        "Keld Jørn Simonsen"
    );
    assert_eq!(d("=?ISO-8859-1?Q?Andr=E9?= Pirard"), "André Pirard");
    assert_eq!(
        d("=?ISO-8859-1?B?SWYgeW91IGNhbiByZWFkIHRoaXMgeW8=?="),
        "If you can read this yo"
    );
    assert_eq!(d("(=?ISO-8859-1?Q?a?=)"), "(a)");
    assert_eq!(d("(=?ISO-8859-1?Q?a?= b)"), "(a b)");
    // White space between two encoded words goes; other text stays.
    assert_eq!(d("=?ISO-8859-1?Q?a?= =?ISO-8859-1?Q?b?="), "ab");
    assert_eq!(d("=?ISO-8859-1?Q?a?=  \t =?ISO-8859-1?Q?b?="), "ab");
    assert_eq!(d("=?ISO-8859-1?Q?a_b?="), "a b");
    assert_eq!(
        d("=?ISO-8859-1?Q?a?= =?ISO-8859-2?Q?b?="),
        "a =?ISO-8859-2?Q?b?=",
        "an unknown charset stays"
    );
    assert_eq!(d("=?utf-8?B?4oKs?= euro"), "€ euro");
    assert_eq!(d("=?utf-8*en?Q?hi?="), "hi");
    for stays in [
        "=?utf-8?X?abc?=",
        "=?utf-8?B?!!!?=",
        "=?utf-8?B?abc",
        "=? ?=",
        "=?a?B?=",
        "plain",
        "=?=?=",
    ] {
        assert_eq!(d(stays), stays);
    }
}

#[test]
fn encoded_words_round_trip() {
    for s in [
        "héllo wörld",
        "日本語のメール",
        "a",
        "",
        &"é".repeat(200),
        "emoji 🎉 here",
    ] {
        let e = encode_words(s);
        assert!(e.split("\r\n").all(|l| l.len() <= 76), "{e:?}");
        assert_eq!(decode_words(&e.replace("\r\n ", " ")), s);
    }
}

#[test]
fn transfer_encodings() {
    assert_eq!(base64_decode(b"SGVsbG8=").unwrap(), b"Hello");
    assert_eq!(
        base64_decode(b"SGVs\r\nbG8").unwrap(),
        b"Hello",
        "folded, unpadded"
    );
    assert_eq!(base64_decode(b"").unwrap(), b"");
    for bad in ["S", "SGV$", "SG=Vs", "SGVsbG8===", "====", "SGVs=bG8"] {
        assert!(base64_decode(bad.as_bytes()).is_err(), "{bad}");
    }
    assert_eq!(
        base64_encode(b"Many hands make light work."),
        "TWFueSBoYW5kcyBtYWtlIGxpZ2h0IHdvcmsu"
    );
    for n in 0..20 {
        let data: Vec<u8> = (0..n as u8).collect();
        assert_eq!(
            base64_decode(base64_encode(&data).as_bytes()).unwrap(),
            data
        );
    }
    // RFC 2045 6.7: `=3D`, soft breaks, trailing white space is not part of it.
    assert_eq!(
        qp_decode(b"a=3Db =\r\nc  \r\nd=C3=A9\r\n"),
        b"a=b c\r\nd\xC3\xA9\r\n"
    );
    assert_eq!(qp_decode(b"bad =ZZ and =4"), b"bad =ZZ and =4");
    let text = "ligne un \r\nlà-bas = ok\r\n".repeat(20);
    assert_eq!(
        qp_decode(qp_encode(text.as_bytes()).as_bytes()),
        text.as_bytes()
    );
    assert!(
        qp_encode(text.as_bytes())
            .split("\r\n")
            .all(|l| l.len() <= 76)
    );
}

#[test]
fn charsets() {
    assert_eq!(decode_charset("ISO-8859-1", b"caf\xE9").unwrap(), "café");
    assert_eq!(
        decode_charset("windows-1252", b"\x80 \x93q\x94").unwrap(),
        "€ “q”"
    );
    assert_eq!(decode_charset("iso-8859-15", b"\xA4").unwrap(), "€");
    assert_eq!(decode_charset("utf-8", b"a\xFFb").unwrap(), "a\u{FFFD}b");
    assert_eq!(decode_charset("US-ASCII", b"a\xE9").unwrap(), "a\u{FFFD}");
    assert_eq!(
        decode_charset("shift_jis", b"x"),
        Err(Error::Unsupported("charset"))
    );
}

const SIMPLE: &[u8] = b"From: Pat <pat@example.com>\r\nTo: a@b.test,\r\n c@d.test\r\nSubject: =?utf-8?Q?caf=C3=A9?=\r\n  and more\r\nX-Empty:\r\nContent-Type: text/plain; charset=iso-8859-1\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\ncaf=E9 au lait\r\n";

#[test]
fn a_simple_message() {
    let p = parse(SIMPLE, &lim()).unwrap();
    assert_eq!(
        p.headers.get("TO"),
        Some("a@b.test,\r\n c@d.test".replace("\r\n", "").as_str())
    );
    assert_eq!(p.headers.get("x-empty"), Some(""));
    assert_eq!(p.headers.len(), 6);
    assert_eq!(p.content_type.media, "text/plain");
    assert_eq!(p.text(&lim()).unwrap(), "café au lait\r\n");
    assert_eq!(
        decode_words(p.headers.get("subject").unwrap()),
        "café  and more"
    );
    let to = parse_address_list(p.headers.get("to").unwrap(), &lim()).unwrap();
    assert_eq!(to.len(), 2);
}

#[test]
fn rfc_2046_multipart_with_preamble_epilogue_and_nesting() {
    let msg = b"MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"outer\"\r\n\r\nThis is the preamble.\r\n--outer\r\nContent-Type: multipart/alternative; boundary=inner\r\n\r\n--inner\r\nContent-Type: text/plain; charset=us-ascii\r\n\r\nplain text\r\n--inner\r\nContent-Type: text/html\r\n\r\n<b>html</b>\r\n--inner--\r\n\r\n--outer\r\nContent-Type: application/pdf; name=\"r.pdf\"\r\nContent-Disposition: attachment; filename=\"../../etc/passwd\"\r\nContent-Transfer-Encoding: base64\r\n\r\nSGVsbG8=\r\n--outer--\r\nThis is the epilogue.\r\n";
    let p = parse(msg, &lim()).unwrap();
    let Body::Multipart(parts) = &p.body else {
        panic!()
    };
    assert_eq!(parts.len(), 2);
    let Body::Multipart(alt) = &parts[0].body else {
        panic!()
    };
    assert_eq!(alt.len(), 2);
    assert_eq!(alt[0].text(&lim()).unwrap(), "plain text");
    assert_eq!(alt[1].content_type.media, "text/html");
    assert_eq!(
        p.first_plain_text().unwrap().text(&lim()).unwrap(),
        "plain text"
    );
    let att = p.attachments();
    assert_eq!(att.len(), 1);
    assert_eq!(att[0].decoded(&lim()).unwrap(), b"Hello");
    assert_eq!(
        att[0].filename().as_deref(),
        Some("passwd"),
        "a path is cut to its name"
    );
    assert!(
        p.decoded(&lim()).is_err(),
        "a multipart has no body of its own"
    );
}

#[test]
fn a_boundary_that_is_a_prefix_of_another_does_not_split_there() {
    let msg = b"Content-Type: multipart/mixed; boundary=abc\r\n\r\n--abc\r\n\r\none\r\n--abcd\r\ntwo\r\n--abc--\r\n";
    let p = parse(msg, &lim()).unwrap();
    let Body::Multipart(parts) = &p.body else {
        panic!()
    };
    assert_eq!(parts.len(), 1);
    assert_eq!(parts[0].decoded(&lim()).unwrap(), b"one\r\n--abcd\r\ntwo");
}

#[test]
fn a_message_cut_off_inside_a_multipart_keeps_what_it_had() {
    let msg = b"Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\n\r\nfirst\r\n--b\r\n\r\nsecond, cut";
    let Body::Multipart(parts) = parse(msg, &lim()).unwrap().body else {
        panic!()
    };
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[1].decoded(&lim()).unwrap(), b"second, cut");
}

#[test]
fn rfc_2231_parameters() {
    let ct = parse_content_type(
        "application/x; title*=us-ascii'en-us'This%20is%20%2A%2A%2Afun%2A%2A%2A; n*0=\"abc\"; n*1=\"def\"; f*0*=utf-8''%E2%82%AC; f*1*=%20rates; q=\"a \\\"b\\\" c;d\"",
    );
    assert_eq!(ct.param("title"), Some("This is ***fun***"));
    assert_eq!(ct.param("n"), Some("abcdef"));
    assert_eq!(ct.param("f"), Some("€ rates"));
    assert_eq!(ct.param("q"), Some("a \"b\" c;d"));
    assert_eq!(parse_content_type("garbage").media, "text/plain");
    assert_eq!(
        parse_content_type("TEXT/HTML; Charset=UTF-8").param("charset"),
        Some("UTF-8")
    );
}

#[test]
fn message_rfc822_and_digest_parts_are_read_inside() {
    let msg = b"Content-Type: multipart/digest; boundary=d\r\n\r\n--d\r\n\r\nSubject: inner\r\n\r\ninner body\r\n--d--\r\n";
    let Body::Multipart(parts) = parse(msg, &lim()).unwrap().body else {
        panic!()
    };
    assert_eq!(parts[0].content_type.media, "message/rfc822");
    let Body::Message(inner) = &parts[0].body else {
        panic!()
    };
    assert_eq!(inner.headers.get("subject"), Some("inner"));
    assert_eq!(inner.decoded(&lim()).unwrap(), b"inner body");
}

#[test]
fn filenames_are_made_safe() {
    for (given, safe) in [
        ("../../etc/passwd", "passwd"),
        ("..\\..\\win.ini", "win.ini"),
        ("C:\\x\\y.txt", "y.txt"),
        (".bashrc", "bashrc"),
        ("a\u{0}b\r\nc.txt", "abc.txt"),
        ("", "attachment"),
        ("...", "attachment"),
        ("/", "attachment"),
        ("a<b>|c?.txt", "abc.txt"),
    ] {
        assert_eq!(safe_filename(given), safe, "{given:?}");
    }
    assert!(safe_filename(&"x".repeat(1000)).len() <= 200);
}

#[test]
fn a_q_word_that_starts_with_an_encoded_byte_is_decoded() {
    let d = |s: &str| decode_words(s);
    assert_eq!(d("=?ISO-8859-1?Q?=E9t=E9?="), "été");
    assert_eq!(d("=?utf-8?Q?=C3=A9?= =?utf-8?Q?=C3=A8?="), "éè");
    assert_eq!(d("=?utf-8?Q?=41?="), "A");
    assert_eq!(d("x =?utf-8?Q?=41=42?= y"), "x AB y");
    assert_eq!(
        d("=?utf-8?B?!?="),
        "=?utf-8?B?!?=",
        "an invalid text stays as written"
    );
    assert_eq!(d("=?utf-8?Q??="), "");
    // The text can be as long as RFC 2047 lets a word be.
    let long = format!("=?utf-8?Q?{}?=", "a".repeat(60));
    assert_eq!(d(&long), "a".repeat(60));
    // A long one is still one word: some senders write a whole name so.
    let longer = format!("=?utf-8?Q?{}?=", "a".repeat(400));
    assert_eq!(d(&longer), "a".repeat(400));
}

#[test]
fn control_characters_in_decoded_text_are_defused() {
    assert_eq!(
        decode_words("=?utf-8?Q?a=1B[31mb=00c=0D=0Ad?="),
        "a\u{FFFD}[31mb\u{FFFD}c\u{FFFD}\u{FFFD}d"
    );
    assert_eq!(decode_words("tab\there"), "tab\there");
    assert_eq!(
        defuse("a\u{7}b\u{85}c\u{7F}"),
        "a\u{FFFD}b\u{FFFD}c\u{FFFD}"
    );
    let m = parse_address_list("\"a\\\u{1B}b\" <x@y.test>", &lim()).unwrap();
    assert_eq!(m[0].name.as_deref(), Some("a\u{FFFD}b"));
}

#[test]
fn c1_bytes_and_undefined_bytes_are_not_passed_on() {
    assert_eq!(
        decode_charset("iso-8859-1", b"\x93q\x94").unwrap(),
        "\u{201C}q\u{201D}",
        "read as windows-1252"
    );
    assert_eq!(
        decode_charset("windows-1252", b"\x81\x8D\x8F\x90\x9D").unwrap(),
        "\u{FFFD}".repeat(5)
    );
    assert_eq!(
        decode_charset("iso-8859-15", b"\x85\x9F\xA4").unwrap(),
        "\u{FFFD}\u{FFFD}\u{20AC}"
    );
}

#[test]
fn duplicate_and_mixed_parameters_have_one_value() {
    let ct = parse_content_type("multipart/mixed; boundary=a; boundary=b");
    assert_eq!(ct.param("boundary"), Some("a"));
    let ct = parse_content_type("application/pdf; name=\"a.pdf\"; name*=UTF-8''b%20c.pdf");
    assert_eq!(
        ct.param("name"),
        Some("b c.pdf"),
        "the extended form wins over the plain one"
    );
    let ct = parse_content_type("text/plain; charset=utf-8; charset=koi8-r");
    assert_eq!(ct.param("charset"), Some("utf-8"));
    // Continuations: from 0 up to a gap, the first of a repeated index.
    let ct = parse_content_type("x/y; n*0=ab; n*1=cd; n*1=XX; n*3=zz");
    assert_eq!(ct.param("n"), Some("abcd"));
    let ct = parse_content_type("x/y; n*1=cd");
    assert_eq!(ct.param("n"), Some(""), "no segment 0");
    let ct = parse_content_type("x/y; n=plain; n*0=seg0; n*1=seg1");
    assert_eq!(ct.param("n"), Some("seg0seg1"));
    // The charset is read from segment 0 only.
    let ct = parse_content_type("x/y; f*0*=utf-8''%E2%82; f*1*=%AC; f*2*=utf-8''%41");
    assert_eq!(ct.param("f"), Some("€utf-8''A"));
    assert_eq!(ct.params.len(), 1);
}

#[test]
fn a_comment_in_a_content_type_is_not_part_of_it() {
    let ct = parse_content_type("multipart/mixed (x (nested)); boundary=b");
    assert_eq!(ct.media, "multipart/mixed");
    assert_eq!(ct.param("boundary"), Some("b"));
    let ct = parse_content_type("text/plain; charset=us-ascii (Plain text)");
    assert_eq!(ct.param("charset"), Some("us-ascii"));
    let ct = parse_content_type("text/plain; name=\"a (b).txt\" (c)");
    assert_eq!(ct.param("name"), Some("a (b).txt"));
    let ct = parse_content_type("text/plain (unclosed; charset=x");
    assert_eq!(ct.media, "text/plain");
    let msg = b"Content-Type: text/plain; charset=us-ascii (Plain text)\r\nContent-Transfer-Encoding: base64 (note)\r\n\r\nSGk=";
    assert_eq!(parse(msg, &lim()).unwrap().text(&lim()).unwrap(), "Hi");
}

#[test]
fn a_forwarded_message_is_an_attachment_whatever_its_encoding() {
    let msg = b"Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\n\r\nbody\r\n--b\r\nContent-Type: message/rfc822\r\nContent-Disposition: attachment; filename=fwd.eml\r\nContent-Transfer-Encoding: 7bit\r\n\r\nSubject: fwd\r\n\r\ninner\r\n--b--\r\n";
    let p = parse(msg, &lim()).unwrap();
    let att = p.attachments();
    assert_eq!(att.len(), 1);
    assert_eq!(att[0].filename().as_deref(), Some("fwd.eml"));
    assert!(matches!(att[0].body, Body::Message(_)));
}

#[test]
fn invisible_and_reordering_characters_are_not_in_a_file_name() {
    // `invoice` U+202E `fdp.exe` shows as `invoiceexe.pdf`.
    assert_eq!(safe_filename("invoice\u{202E}fdp.exe"), "invoicefdp.exe");
    for c in [
        '\u{200B}',
        '\u{200C}',
        '\u{200D}',
        '\u{FEFF}',
        '\u{2066}',
        '\u{2069}',
        '\u{202A}',
        '\u{061C}',
        '\u{00AD}',
        '\u{2028}',
        '\u{E0041}',
        // Egyptian hieroglyph format controls, the variation selectors and
        // the Mongolian free variation selectors draw nothing either.
        '\u{13430}',
        '\u{1343F}',
        '\u{FE00}',
        '\u{FE0F}',
        '\u{E0100}',
        '\u{E01EF}',
        '\u{180B}',
        '\u{180D}',
        '\u{180F}',
        // textsafe's list: the grapheme joiner, the Hangul fillers, the Khmer
        // inherent vowels, the unassigned U+FFF0..U+FFF8 and the plane-14
        // ignorables were missing here before.
        '\u{034F}',
        '\u{115F}',
        '\u{3164}',
        '\u{FFA0}',
        '\u{17B4}',
        '\u{FFF0}',
        '\u{FFF8}',
        '\u{E0000}',
        '\u{E0FFF}',
    ] {
        assert_eq!(safe_filename(&format!("a{c}b.txt")), "ab.txt", "{c:?}");
    }
    // As an encoded word, and through RFC 2231.
    let msg = "Content-Type: application/x\r\nContent-Disposition: attachment; filename=\"=?utf-8?B?aW52b2ljZeKArmZkcC5leGU=?=\"\r\n\r\n";
    assert_eq!(
        parse(msg.as_bytes(), &lim()).unwrap().filename().as_deref(),
        Some("invoicefdp.exe")
    );
    let msg = "Content-Type: application/x\r\nContent-Disposition: attachment; filename*=utf-8''invoice%E2%80%AEfdp.exe\r\n\r\n";
    assert_eq!(
        parse(msg.as_bytes(), &lim()).unwrap().filename().as_deref(),
        Some("invoicefdp.exe")
    );
}

#[test]
fn each_segment_uses_its_own_star() {
    let ct = parse_content_type("x/y; filename*0*=utf-8''report%20; filename*1=\"100%25.pdf\"");
    assert_eq!(ct.param("filename"), Some("report 100%25.pdf"));
    let ct = parse_content_type("x/y; filename*0=\"report-\"; filename*1*=%E2%82%AC.pdf");
    assert_eq!(ct.param("filename"), Some("report-€.pdf"));
    // RFC 2231's own example mixes them.
    let ct = parse_content_type(
        "message/external-body; URL*0=\"ftp://\"; URL*1=\"cs.utk.edu/pub/moore/bulk-mailer/bulk-mailer.tar\"",
    );
    assert_eq!(
        ct.param("url"),
        Some("ftp://cs.utk.edu/pub/moore/bulk-mailer/bulk-mailer.tar")
    );
    // The charset prefix is read from segment 0 only.
    let ct = parse_content_type("x/y; f*0*=utf-8''a; f*1*=utf-8''b");
    assert_eq!(ct.param("f"), Some("autf-8''b"));
}

#[test]
fn a_boundary_given_in_more_than_one_form_is_refused() {
    let m = |ct: &str| format!("Content-Type: {ct}\r\n\r\n--a\r\n\r\nx\r\n--a--\r\n");
    let refused = Error::Malformed("multipart without a usable boundary");
    for ct in [
        "multipart/mixed; boundary=a; boundary=b",
        "multipart/mixed; boundary=a; boundary*=''b",
        "multipart/mixed; boundary*=utf-8''a",
        "multipart/mixed; boundary*0=a",
        "multipart/mixed; boundary*0*=utf-8''a",
        "multipart/mixed; boundary=a; boundary*1=b",
        "multipart/mixed; boundary=\"a\"; boundary=\"a\"",
    ] {
        assert_eq!(
            parse(m(ct).as_bytes(), &lim()).unwrap_err(),
            refused,
            "{ct}"
        );
    }
    assert!(parse(m("multipart/mixed; boundary=a").as_bytes(), &lim()).is_ok());
    // A segment index is ASCII digits and nothing else: `+1` is no index.
    let ct = parse_content_type("x/y; n*+1=zz; n*0=ab");
    assert_eq!(ct.param("n"), Some("ab"));
    let ct = parse_content_type("x/y; n*+0=zz");
    assert_eq!(ct.param("n"), None);
}

#[test]
fn a_forwarded_message_can_be_saved_as_it_is() {
    let inner = "Subject: fwd\r\n\r\ninner body\r\n";
    let msg = format!(
        "Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: message/rfc822\r\nContent-Disposition: attachment; filename=fwd.eml\r\n\r\n{inner}\r\n--b--\r\n"
    );
    let p = parse(msg.as_bytes(), &lim()).unwrap();
    let att = p.attachments();
    assert_eq!(att.len(), 1);
    assert_eq!(att[0].decoded(&lim()).unwrap(), inner.as_bytes());
    let mut small = lim();
    small.max_decoded = 4;
    assert!(matches!(att[0].decoded(&small), Err(Error::TooLarge(_))));
}

#[test]
fn an_attachment_is_what_the_disposition_says() {
    let part = |d: &str| {
        let m = format!("Content-Type: application/x\r\nContent-Disposition: {d}\r\n\r\nx");
        let p = parse(m.as_bytes(), &lim()).unwrap();
        p.is_attachment()
    };
    assert!(part("attachment; filename=a.pdf"));
    assert!(part("Attachment"));
    assert!(part("(a comment) attachment; filename=a.pdf"));
    assert!(!part("(fwd) inline; filename=a.pdf"));
    assert!(!part("attachmentx"));
    assert!(!part("inline"));
}
