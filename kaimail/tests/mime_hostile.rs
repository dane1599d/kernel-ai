//! The reader and the writer against hostile input: nesting and part bombs,
//! oversize and malformed headers, and header injection by CR and LF.

use kaimail::compose::Draft;
use kaimail::header::*;
use kaimail::mime::*;
use kaimail::{Error, Limits};

fn lim() -> Limits {
    Limits::default()
}

fn nested(depth: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for i in 0..depth {
        out.extend_from_slice(
            format!("Content-Type: multipart/mixed; boundary=b{i}\r\n\r\n--b{i}\r\n").as_bytes(),
        );
    }
    out.extend_from_slice(b"Content-Type: text/plain\r\n\r\nleaf\r\n");
    for i in (0..depth).rev() {
        out.extend_from_slice(format!("--b{i}--\r\n").as_bytes());
    }
    out
}

#[test]
fn deep_nesting_is_refused_at_the_ceiling() {
    assert!(parse(&nested(8), &lim()).is_ok());
    for depth in [9, 10, 100, 5000] {
        assert_eq!(
            parse(&nested(depth), &lim()).unwrap_err(),
            Error::TooDeep,
            "{depth}"
        );
    }
    let mut l = lim();
    l.max_depth = 2;
    assert_eq!(parse(&nested(3), &l).unwrap_err(), Error::TooDeep);
    // message/rfc822 inside message/rfc822.
    let mut m = Vec::new();
    for _ in 0..50 {
        m.extend_from_slice(b"Content-Type: message/rfc822\r\n\r\n");
    }
    assert_eq!(parse(&m, &lim()).unwrap_err(), Error::TooDeep);
}

#[test]
fn a_part_bomb_is_refused() {
    let mut m = b"Content-Type: multipart/mixed; boundary=b\r\n\r\n".to_vec();
    for _ in 0..2000 {
        m.extend_from_slice(b"--b\r\n\r\nx\r\n");
    }
    m.extend_from_slice(b"--b--\r\n");
    assert_eq!(
        parse(&m, &lim()).unwrap_err(),
        Error::TooLarge("MIME parts")
    );
}

#[test]
fn a_multipart_boundary_must_be_usable() {
    // Each case has a delimiter that matches its boundary, so only the
    // boundary's own rules can refuse it.
    let cases: Vec<(String, String)> = vec![
        ("multipart/mixed".into(), "x".into()),
        ("multipart/mixed; boundary=".into(), "".into()),
        ("multipart/mixed; boundary=\"\"".into(), "".into()),
        (
            format!("multipart/mixed; boundary={}", "x".repeat(71)),
            "x".repeat(71),
        ),
        ("multipart/mixed; boundary=\"a b \"".into(), "a b ".into()),
        (
            "multipart/mixed; boundary*=utf-8''a%0D%0Ab".into(),
            "a\r\nb".into(),
        ),
        (
            "multipart/mixed; boundary*=utf-8''a%00b".into(),
            "a\u{0}b".into(),
        ),
        (
            "multipart/mixed; boundary=\"a\\\u{1}b\"".into(),
            "a\u{1}b".into(),
        ),
        (
            "multipart/mixed; boundary=\"a\u{e9}b\"".into(),
            "a\u{e9}b".into(),
        ),
        ("multipart/mixed; boundary=\"a\\\"b\"".into(), "a\"b".into()),
    ];
    for (ct, boundary) in cases {
        let boundary = boundary.replace(['\r', '\n'], "");
        let m = format!("Content-Type: {ct}\r\n\r\n--{boundary}\r\n\r\nhi\r\n--{boundary}--\r\n");
        assert_eq!(
            parse(m.as_bytes(), &lim()).unwrap_err(),
            Error::Malformed("multipart without a usable boundary"),
            "{ct:?}"
        );
    }
    // And a good one is read, so the refusals above are the boundary's.
    let m = "Content-Type: multipart/mixed; boundary=\"a b'()+_,-./:=?\"\r\n\r\n--a b'()+_,-./:=?\r\n\r\nhi\r\n--a b'()+_,-./:=?--\r\n";
    assert!(parse(m.as_bytes(), &lim()).is_ok());
    let m = b"Content-Type: multipart/mixed; boundary=b\r\n\r\nno delimiter at all";
    assert_eq!(
        parse(m, &lim()).unwrap_err(),
        Error::Malformed("multipart without a delimiter")
    );
}

#[test]
fn the_part_ceiling_is_exact() {
    // (That splitting stops at the ceiling, not after, is counted in src.)
    let mut l = lim();
    l.max_parts = 10;
    let n = |n: usize| {
        let mut m = b"Content-Type: multipart/mixed; boundary=b\r\n\r\n".to_vec();
        for _ in 0..n {
            m.extend_from_slice(b"--b\r\n\r\nx\r\n");
        }
        m.extend_from_slice(b"--b--\r\n");
        m
    };
    assert!(parse(&n(9), &l).is_ok());
    assert_eq!(
        parse(&n(10), &l).unwrap_err(),
        Error::TooLarge("MIME parts")
    );
    let mut many = b"Content-Type: multipart/mixed; boundary=b\r\n\r\n".to_vec();
    for _ in 0..200_000 {
        many.extend_from_slice(b"--b\r\n");
    }
    assert_eq!(parse(&many, &l).unwrap_err(), Error::TooLarge("MIME parts"));
}

#[test]
fn a_hostile_body_does_not_allocate_past_the_ceiling_first() {
    let mut l = lim();
    l.max_decoded = 1000;
    let b64 = format!(
        "Content-Transfer-Encoding: base64\r\n\r\n{}",
        "QUFB".repeat(5000)
    );
    assert!(matches!(
        parse(b64.as_bytes(), &l).unwrap().decoded(&l),
        Err(Error::TooLarge(_))
    ));
    let qp = format!(
        "Content-Transfer-Encoding: quoted-printable\r\n\r\n{}",
        "=41".repeat(5000)
    );
    assert!(matches!(
        parse(qp.as_bytes(), &l).unwrap().decoded(&l),
        Err(Error::TooLarge(_))
    ));
    let raw = format!("\r\n{}", "a".repeat(2000));
    assert!(matches!(
        parse(raw.as_bytes(), &l).unwrap().decoded(&l),
        Err(Error::TooLarge(_))
    ));
    let ok = format!("\r\n{}", "a".repeat(1000));
    assert_eq!(
        parse(ok.as_bytes(), &l).unwrap().decoded(&l).unwrap().len(),
        1000
    );
}

#[test]
fn a_header_line_counts_its_name_and_long_subjects_fold() {
    let to = Mailbox::new(None, "a@b.test").unwrap();
    // 998 octets with `Subject: ` is 1007: refused, not written.
    let long_word = "x".repeat(998);
    assert!(matches!(
        draft(&long_word, "b", to.clone()).build(),
        Err(Error::TooLarge(_))
    ));
    // Words fold at white space instead, and read back as they were.
    let words = "word ".repeat(400);
    let subject = words.trim_end();
    let wire = draft(subject, "b", to).build().unwrap();
    let text = String::from_utf8(wire.clone()).unwrap();
    assert!(text.split("\r\n").all(|l| l.len() <= 998));
    assert!(text.split("\r\n").all(|l| l.len() <= 80), "folded near 78");
    let p = parse(&wire, &lim()).unwrap();
    assert_eq!(p.headers.get("subject"), Some(subject));
}
#[test]
fn oversize_and_malformed_headers_are_refused() {
    let long = format!("Subject: {}\r\n\r\n", "x".repeat(9000));
    assert_eq!(
        parse(long.as_bytes(), &lim()).unwrap_err(),
        Error::TooLarge("header line")
    );
    let mut many = String::new();
    for i in 0..300 {
        many.push_str(&format!("X-{i}: v\r\n"));
    }
    assert_eq!(
        parse(many.as_bytes(), &lim()).unwrap_err(),
        Error::TooLarge("header fields")
    );
    let mut folded = String::from("Subject: a\r\n");
    for _ in 0..20_000 {
        folded.push_str(" fold\r\n");
    }
    assert!(
        parse(folded.as_bytes(), &lim()).is_err(),
        "a folded header over the block ceiling"
    );
    for bad in [
        &b"no colon here\r\n\r\n"[..],
        b" starts with a fold\r\n\r\n",
        b"Na me: x\r\n\r\n",
        b": empty name\r\n\r\n",
        b"Subject: a\rb\r\n\r\n",
        b"Subject: a\0b\r\n\r\n",
    ] {
        assert!(parse(bad, &lim()).is_err(), "{bad:?}");
    }
    // A bare LF is accepted as a line end; a header-only input needs no blank line.
    assert_eq!(
        parse(b"A: 1\nB: 2\n\nbody", &lim()).unwrap().headers.len(),
        2
    );
    assert_eq!(parse(b"A: 1", &lim()).unwrap().headers.get("a"), Some("1"));
}

#[test]
fn decoded_size_is_bounded() {
    let mut l = lim();
    l.max_decoded = 100;
    let b64 = "QUFB".repeat(200);
    let m = format!("Content-Transfer-Encoding: base64\r\n\r\n{b64}");
    let p = parse(m.as_bytes(), &lim()).unwrap();
    assert!(matches!(p.decoded(&l), Err(Error::TooLarge(_))));
    assert_eq!(p.decoded(&lim()).unwrap().len(), 600);
    let huge = vec![b'A'; 1000];
    let m = [b"\r\n".as_slice(), &huge].concat();
    assert!(matches!(
        parse(&m, &lim()).unwrap().decoded(&l),
        Err(Error::TooLarge(_))
    ));
}

#[test]
fn unknown_encodings_and_charsets_are_unsupported_not_guessed() {
    let m = b"Content-Transfer-Encoding: x-uuencode\r\n\r\nbegin 644 x\r\n";
    let p = parse(m, &lim()).unwrap();
    assert_eq!(
        p.decoded(&lim()),
        Err(Error::Unsupported("transfer encoding"))
    );
    let m = b"Content-Type: text/plain; charset=koi8-r\r\n\r\nhi";
    assert_eq!(
        parse(m, &lim()).unwrap().text(&lim()),
        Err(Error::Unsupported("charset"))
    );
    let m = b"Content-Type: image/png\r\n\r\nhi";
    assert!(parse(m, &lim()).unwrap().text(&lim()).is_err());
}

#[test]
fn address_bombs_are_refused() {
    let l = lim();
    let many = "a@b.test, ".repeat(2000);
    assert_eq!(
        parse_address_list(&many, &l).unwrap_err(),
        Error::TooLarge("addresses")
    );
    let deep = format!("a@b.test ({}x{})", "(".repeat(100), ")".repeat(100));
    assert_eq!(parse_address_list(&deep, &l).unwrap_err(), Error::TooDeep);
    assert!(parse_address_list(&format!("\"{}", "a".repeat(100_000)), &l).is_err());
    assert!(parse_address_list("a@b\u{1}c", &l).is_err());
    assert!(parse_address_list(&"x".repeat(100_000), &l).is_err());
}

#[test]
fn nothing_panics_on_random_or_mutated_messages() {
    let mut seed = 0xdead_beef_cafe_f00d_u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let corpus: Vec<Vec<u8>> = vec![
        nested(4),
        b"From: \"A B\" <a@b.test>, c@d.test\r\nSubject: =?utf-8?B?aGk=?= x\r\nContent-Type: multipart/alternative; boundary=zz\r\n\r\n--zz\r\nContent-Type: text/plain; charset=iso-8859-1\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\ncaf=E9=\r\n--zz\r\nContent-Type: application/x; name*0=a; name*1*=%41\r\n\r\n\r\n--zz--\r\n".to_vec(),
    ];
    let small = Limits {
        max_depth: 4,
        max_parts: 20,
        ..Limits::default()
    };
    for _ in 0..5000 {
        let mut m = corpus[next() as usize % corpus.len()].clone();
        for _ in 0..1 + next() % 5 {
            let at = next() as usize % m.len();
            match next() % 3 {
                0 => m[at] = next() as u8,
                1 => m.insert(at, b"\r\n:=?;\"()<>@[]-"[next() as usize % 15]),
                _ => m.truncate(at.max(1)),
            }
        }
        if let Ok(p) = parse(&m, &small) {
            let _ = p.text(&small);
            let _ = p.decoded(&small);
            let _ = p.filename();
            let _ = p.attachments();
            for (_, v) in p.headers.iter() {
                let _ = parse_address_list(v, &small);
                let _ = kaimail::text::decode_words(v);
            }
        }
    }
    for _ in 0..500 {
        let junk: Vec<u8> = (0..200).map(|_| next() as u8).collect();
        let _ = parse(&junk, &small);
        let _ = parse_address_list(&String::from_utf8_lossy(&junk), &small);
    }
}

fn draft<'a>(subject: &'a str, body: &'a str, to: Mailbox) -> Draft<'a> {
    Draft {
        from: Mailbox::new(Some("Sender"), "me@example.com").unwrap(),
        to: vec![to],
        cc: vec![],
        bcc: vec![],
        subject,
        date: "Tue, 1 Jul 2025 10:52:37 +0200",
        message_id: "<abc.123@example.com>",
        in_reply_to: None,
        body,
    }
}

#[test]
fn a_line_break_in_a_subject_is_refused_not_written() {
    let to = Mailbox::new(None, "you@example.org").unwrap();
    for subject in [
        "hi\r\nBcc: evil@x.test",
        "hi\nBcc: evil@x.test",
        "hi\rBcc: evil@x.test",
        "a\0b",
    ] {
        let e = draft(subject, "body", to.clone()).build().unwrap_err();
        assert!(matches!(e, Error::Injection(_)), "{subject:?}");
    }
}

#[test]
fn a_line_break_in_an_address_or_a_name_is_refused_or_escaped() {
    for bad in [
        "a@b.test\r\nBcc: e@x.test",
        "a@b.test\nX: y",
        "a\r@b.test",
        "a@b\0.test",
    ] {
        assert!(
            matches!(Mailbox::new(None, bad), Err(Error::Injection(_))),
            "{bad:?}"
        );
    }
    for bad in ["N\r\nBcc: e@x.test", "N\nX", "N\0"] {
        assert!(
            matches!(
                Mailbox::new(Some(bad), "a@b.test"),
                Err(Error::Injection(_))
            ),
            "{bad:?}"
        );
    }
    // Not one address.
    for bad in [
        "a@b.test, c@d.test",
        "<a@b.test>",
        "N <a@b.test>",
        "a@b.test (c)",
        "",
    ] {
        assert!(Mailbox::new(None, bad).is_err(), "{bad:?}");
    }
    // The fields are public, so a mailbox can be made with a line break in a
    // name: the writer encodes it, and refuses one in the address.
    let to = Mailbox {
        name: Some("N\r\nBcc: e@x.test".into()),
        local: "a".into(),
        domain: "b.test".into(),
    };
    let out = String::from_utf8(draft("s", "b", to).build().unwrap()).unwrap();
    assert!(!out.contains("\r\nBcc:"), "{out}");
    assert!(out.contains("=?utf-8?B?"));
    for (local, domain) in [
        ("a\r\nBcc: e@x.test", "b.test"),
        ("a", "b.test\r\nBcc: e@x.test"),
        ("a\nb", "c.test"),
    ] {
        let to = Mailbox {
            name: None,
            local: local.into(),
            domain: domain.into(),
        };
        assert!(
            matches!(draft("s", "b", to).build(), Err(Error::Injection(_))),
            "{local:?} {domain:?}"
        );
    }
    let mut d = draft("s", "b", Mailbox::new(None, "a@b.test").unwrap());
    d.message_id = "<x@y>\r\nBcc: e@x.test";
    assert!(d.build().is_err());
    d.message_id = "<x@y>";
    d.date = "Tue\r\nBcc: e@x.test";
    assert!(d.build().is_err());
    d.date = "ok";
    d.in_reply_to = Some("<a>\r\nX: y");
    assert!(d.build().is_err());
}

#[test]
fn a_composed_message_reads_back_and_bcc_stays_out() {
    let to = Mailbox::new(Some("Jörg \"J\" Müller, Dr."), "joerg@example.org").unwrap();
    let mut d = draft(
        "Réunion à 14 h — 日本語",
        "line one\n.\nlé line\r\nlast",
        to,
    );
    d.cc = vec![Mailbox::new(Some("C"), "c@example.org").unwrap()];
    d.bcc = vec![Mailbox::new(None, "secret@example.org").unwrap()];
    d.in_reply_to = Some("<prev@example.org>");
    let wire = d.build().unwrap();
    let text = String::from_utf8(wire.clone()).unwrap();
    assert!(!text.contains("secret@example.org"), "{text}");
    assert!(!text.to_ascii_lowercase().contains("bcc"));
    assert_eq!(d.recipients().len(), 3);
    assert!(text.is_ascii());
    assert!(text.split("\r\n").all(|l| l.len() <= 998));
    assert!(!text.replace("\r\n", "").contains('\n') && !text.replace("\r\n", "").contains('\r'));
    let p = parse(&wire, &lim()).unwrap();
    assert_eq!(decode_subject(&p), "Réunion à 14 h — 日本語");
    let to = parse_address_list(p.headers.get("to").unwrap(), &lim()).unwrap();
    assert_eq!(to[0].name.as_deref(), Some("Jörg \"J\" Müller, Dr."));
    assert_eq!(to[0].addr_spec(), "joerg@example.org");
    assert_eq!(p.headers.get("in-reply-to"), Some("<prev@example.org>"));
    assert_eq!(p.text(&lim()).unwrap(), "line one\r\n.\r\nlé line\r\nlast");
}

fn decode_subject(p: &Part<'_>) -> String {
    kaimail::text::decode_words(p.headers.get("subject").unwrap())
}

#[test]
fn a_plain_ascii_body_stays_plain_and_a_long_line_is_encoded() {
    let to = Mailbox::new(None, "a@b.test").unwrap();
    let wire = draft("s", "hello\n.\nworld", to.clone()).build().unwrap();
    let text = String::from_utf8(wire).unwrap();
    assert!(text.ends_with("\r\n\r\nhello\r\n.\r\nworld"), "{text}");
    assert!(text.contains("Content-Transfer-Encoding: 7bit"));
    let long = "x".repeat(2000);
    let wire = draft("s", &long, to).build().unwrap();
    let p = parse(&wire, &lim()).unwrap();
    assert_eq!(p.text(&lim()).unwrap(), long);
    assert!(
        String::from_utf8(wire)
            .unwrap()
            .contains("Content-Transfer-Encoding: base64")
    );
    assert!(
        draft("s", "a\0b", Mailbox::new(None, "a@b.test").unwrap())
            .build()
            .is_err()
    );
}

#[test]
fn a_draft_needs_a_recipient() {
    let mut d = draft("s", "b", Mailbox::new(None, "a@b.test").unwrap());
    d.to.clear();
    assert!(d.build().is_err());
}

#[test]
fn quoted_printable_past_the_ceiling_is_refused_exactly() {
    let mut l = lim();
    l.max_decoded = 1000;
    // One line, raw under twice the ceiling, decoded over it.
    let m = format!(
        "Content-Transfer-Encoding: quoted-printable\r\n\r\n{}",
        "a".repeat(1500)
    );
    assert_eq!(
        parse(m.as_bytes(), &l).unwrap().decoded(&l),
        Err(Error::TooLarge("decoded body"))
    );
    let m = format!(
        "Content-Transfer-Encoding: quoted-printable\r\n\r\n{}",
        "a".repeat(1000)
    );
    assert_eq!(
        parse(m.as_bytes(), &l).unwrap().decoded(&l).unwrap().len(),
        1000
    );
    let m = format!(
        "Content-Transfer-Encoding: base64\r\n\r\n{}",
        "QUFB".repeat(500)
    );
    assert_eq!(
        parse(m.as_bytes(), &l).unwrap().decoded(&l),
        Err(Error::TooLarge("decoded body"))
    );
}

#[test]
fn a_folded_header_never_has_a_line_of_white_space_alone() {
    let to = Mailbox::new(None, "a@b.test").unwrap();
    for subject in [
        format!("{} ", "x".repeat(69)),
        format!("x{}", " ".repeat(100)),
        format!("{} {}", "x".repeat(70), " ".repeat(30)),
        format!("a{}b", " ".repeat(200)),
        format!("{}  ", "word ".repeat(30)),
        "  leading".to_string(),
    ] {
        let wire = draft(&subject, "b", to.clone()).build().unwrap();
        let text = String::from_utf8(wire.clone()).unwrap();
        let head = text.split("\r\n\r\n").next().unwrap();
        for line in head.split("\r\n") {
            assert!(
                !line.trim_matches([' ', '\t']).is_empty(),
                "{line:?} in {head:?}"
            );
        }
        let p = parse(&wire, &lim()).unwrap();
        // Trailing white space is dropped, and a fold is the space it stands on.
        assert_eq!(
            p.headers.get("subject").unwrap().replace("  ", " ").trim(),
            subject.replace("  ", " ").trim()
        );
    }
}

#[test]
fn a_boundary_past_the_parameter_cap_is_not_missed() {
    let params: String = (0..140).map(|i| format!("; p{i}=1")).collect();
    for ct in [
        format!("multipart/mixed; boundary=a{params}; boundary=b"),
        format!("multipart/mixed{params}; boundary=a; boundary=b"),
        format!("multipart/mixed; boundary=a{params}"),
    ] {
        let m = format!("Content-Type: {ct}\r\n\r\n--a\r\n\r\nx\r\n--a--\r\n");
        assert_eq!(
            parse(m.as_bytes(), &lim()).unwrap_err(),
            Error::Malformed("multipart without a usable boundary"),
            "{}",
            &ct[..40]
        );
    }
    // A long list that ends before the cap is fine.
    let few: String = (0..20).map(|i| format!("; p{i}=1")).collect();
    let m =
        format!("Content-Type: multipart/mixed; boundary=a{few}\r\n\r\n--a\r\n\r\nx\r\n--a--\r\n");
    assert!(parse(m.as_bytes(), &lim()).is_ok());
}

#[test]
fn a_tab_in_a_date_does_not_leave_a_white_space_line() {
    let to = Mailbox::new(None, "a@b.test").unwrap();
    for date in [
        format!("{} \t", "x".repeat(70)),
        format!(
            "Tue,\t1 Jul 2025 {}\t\t\t{}",
            "1".repeat(60),
            "2".repeat(30)
        ),
        format!("{}\t{}", "x".repeat(75), "\t".repeat(20)),
    ] {
        let mut d = draft("s", "b", to.clone());
        d.date = &date;
        let text = String::from_utf8(d.build().unwrap()).unwrap();
        let head = text.split("\r\n\r\n").next().unwrap();
        for line in head.split("\r\n") {
            assert!(!line.trim_matches([' ', '\t']).is_empty(), "{line:?}");
        }
    }
}
