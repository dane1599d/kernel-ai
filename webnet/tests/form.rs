//! HTML form encoding: the URL Standard's urlencoded vectors (the shape of the
//! web-platform-tests `urlsearchparams` files, each value worked out from the
//! standard; nothing is fetched), multipart bytes, and hostile input.
use webnet::form::{
    CHARSET, Entry, Error, Limits, Value, accept_charset, boundary_from_nonce, check_charset,
    from_utf16, multipart, multipart_with_boundary, normalize_newlines, parse, serialize,
    submit_urlencoded,
};

fn l() -> Limits {
    Limits::default()
}

fn pairs(input: &str) -> Vec<(String, String)> {
    parse(input.as_bytes(), &l()).unwrap()
}

fn p(a: &str, b: &str) -> (String, String) {
    (a.into(), b.into())
}

#[test]
fn parse_vectors() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        ("", &[]),
        ("&", &[]),
        ("&&&", &[]),
        ("a=b", &[("a", "b")]),
        ("a=b&c=d", &[("a", "b"), ("c", "d")]),
        ("&&a=b&&c=d&&", &[("a", "b"), ("c", "d")]),
        ("a", &[("a", "")]),
        ("a&b", &[("a", ""), ("b", "")]),
        ("a=", &[("a", "")]),
        ("=b", &[("", "b")]),
        ("=", &[("", "")]),
        ("a=b=c", &[("a", "b=c")]),
        ("a==b", &[("a", "=b")]),
        ("a=b&a=c", &[("a", "b"), ("a", "c")]),
        ("a+b=c+d", &[("a b", "c d")]),
        ("%61=%62", &[("a", "b")]),
        ("a=%2B", &[("a", "+")]),
        ("a=%20", &[("a", " ")]),
        ("a=+", &[("a", " ")]),
        ("a=%2b%2B", &[("a", "++")]),
        ("a=%26%3D", &[("a", "&=")]),
        ("a=%", &[("a", "%")]),
        ("a=%1", &[("a", "%1")]),
        ("a=%zz", &[("a", "%zz")]),
        ("a=%2", &[("a", "%2")]),
        ("a=%%41", &[("a", "%A")]),
        ("%f0%9f%92%a9=%F0%9F%92%A9", &[("\u{1f4a9}", "\u{1f4a9}")]),
        ("a=\u{2603}", &[("a", "\u{2603}")]),
        ("\u{e9}=\u{e9}", &[("\u{e9}", "\u{e9}")]),
        ("a=%ff", &[("a", "\u{fffd}")]),
        ("a=%c3", &[("a", "\u{fffd}")]),
        ("a=%e2%98", &[("a", "\u{fffd}")]),
        ("a=%f0%9f%92", &[("a", "\u{fffd}")]),
        ("a=%c0%af", &[("a", "\u{fffd}\u{fffd}")]),
        ("a=%ed%a0%80", &[("a", "\u{fffd}\u{fffd}\u{fffd}")]),
        ("a=%00", &[("a", "\0")]),
        ("a=%0d%0a", &[("a", "\r\n")]),
        // A leading byte order mark is kept: decoding is "without BOM".
        ("a=%ef%bb%bfx", &[("a", "\u{feff}x")]),
        ("a=b%26c", &[("a", "b&c")]),
        ("?a=b", &[("?a", "b")]),
        ("a=b#c", &[("a", "b#c")]),
        ("a=b;c=d", &[("a", "b;c=d")]),
        (" a = b ", &[(" a ", " b ")]),
        ("a=b\tc", &[("a", "b\tc")]),
    ];
    for (input, want) in cases {
        let want: Vec<_> = want.iter().map(|(a, b)| p(a, b)).collect();
        assert_eq!(pairs(input), want, "{input:?}");
    }
}

#[test]
fn serialize_vectors() {
    let cases: &[(&[(&str, &str)], &str)] = &[
        (&[], ""),
        (&[("a", "b")], "a=b"),
        (&[("a", "b"), ("c", "d")], "a=b&c=d"),
        (&[("a", "b"), ("a", "c")], "a=b&a=c"),
        (&[("", "")], "="),
        (&[("a", "")], "a="),
        (&[("", "b")], "=b"),
        (&[("a b", "c d")], "a+b=c+d"),
        (&[("*-._", "*-._")], "*-._=*-._"),
        (&[("AZaz09", "AZaz09")], "AZaz09=AZaz09"),
        (&[("~", "~")], "%7E=%7E"),
        (&[("!'()", "!'()")], "%21%27%28%29=%21%27%28%29"),
        (&[("&=+%", "&=+%")], "%26%3D%2B%25=%26%3D%2B%25"),
        (&[("a", "\u{e9}")], "a=%C3%A9"),
        (&[("a", "\u{2603}")], "a=%E2%98%83"),
        (&[("a", "\u{1f4a9}")], "a=%F0%9F%92%A9"),
        (&[("a", "\0")], "a=%00"),
        (&[("a", "\r\n")], "a=%0D%0A"),
        (&[("a", "\u{fffd}")], "a=%EF%BF%BD"),
        (&[("a", "/?#[]@")], "a=%2F%3F%23%5B%5D%40"),
        (&[("a", "\u{7f}")], "a=%7F"),
        (&[("a", "\"<>`{}|\\^")], "a=%22%3C%3E%60%7B%7D%7C%5C%5E"),
    ];
    for (input, want) in cases {
        assert_eq!(serialize(input, &l()).unwrap(), *want, "{input:?}");
    }
}

#[test]
fn what_is_serialized_parses_back() {
    let mut seed = 7u64;
    let mut next = |m: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % m
    };
    for _ in 0..500 {
        let mut text = |n: u64| -> String {
            (0..n)
                .map(|_| {
                    let v = match next(4) {
                        0 => 0x20 + next(0x5f) as u32,
                        1 => next(0x800) as u32,
                        2 => 0x10000 + next(0x1000) as u32,
                        _ => next(0x80) as u32,
                    };
                    char::from_u32(v).unwrap_or('?')
                })
                .collect()
        };
        let count = 6;
        let items: Vec<(String, String)> = (0..count).map(|i| (text(i), text(20 - i))).collect();
        let refs: Vec<(&str, &str)> = items.iter().map(|(a, b)| (&**a, &**b)).collect();
        let out = serialize(&refs, &l()).unwrap();
        assert_eq!(parse(out.as_bytes(), &l()).unwrap(), items, "{out}");
    }
}

#[test]
fn a_form_submission_normalizes_newlines_first() {
    let cases = [
        ("a\nb", "a\r\nb"),
        ("a\rb", "a\r\nb"),
        ("a\r\nb", "a\r\nb"),
        ("a\n\rb", "a\r\n\r\nb"),
        ("\n\n", "\r\n\r\n"),
        ("\r\r\n\n", "\r\n\r\n\r\n"),
        ("", ""),
        ("plain", "plain"),
    ];
    for (a, b) in cases {
        assert_eq!(normalize_newlines(a), b, "{a:?}");
    }
    assert_eq!(
        submit_urlencoded(&[("t\n", "x\ry")], &l()).unwrap(),
        "t%0D%0A=x%0D%0Ay"
    );
    // The bare serializer does not.
    assert_eq!(serialize(&[("t\n", "x")], &l()).unwrap(), "t%0A=x");
}

#[test]
fn charset_is_utf_8_only() {
    for ok in [
        "UTF-8",
        "utf-8",
        "utf8",
        " utf-8 ",
        "Unicode-1-1-UTF-8",
        "x-unicode20utf8",
        "UNICODE11UTF8",
        "unicode20utf8",
        "\tutf-8\n",
    ] {
        assert_eq!(check_charset(ok), Ok(()), "{ok:?}");
    }
    for bad in [
        "",
        "iso-8859-1",
        "latin1",
        "windows-1252",
        "shift_jis",
        "gbk",
        "euc-kr",
        "utf-16",
        "utf-16le",
        "utf-7",
        "utf-8x",
        "utf 8",
        "utf-8;",
        "ascii",
        "us-ascii",
        "x-user-defined",
        "utf-\u{0}8",
        "\u{212a}",
        "ＵＴＦ-8",
    ] {
        assert_eq!(check_charset(bad), Err(Error::Charset), "{bad:?}");
    }
    assert_eq!(accept_charset(""), Ok(()));
    assert_eq!(accept_charset("   "), Ok(()));
    assert_eq!(accept_charset("utf-8"), Ok(()));
    // The first label decides, as the first one HTML knows would: iso-8859-1 is
    // windows-1252 there, so it is refused here, not read as UTF-8.
    assert_eq!(accept_charset("iso-8859-1 utf-8"), Err(Error::Charset));
    assert_eq!(accept_charset("x-bogus utf-8"), Err(Error::Charset));
    assert_eq!(accept_charset("UTF-8\tiso-8859-1\n"), Ok(()));
    assert_eq!(accept_charset("iso-8859-1"), Err(Error::Charset));
    assert_eq!(accept_charset("iso-8859-1 shift_jis"), Err(Error::Charset));
    assert_eq!(CHARSET, "UTF-8");
}

const B: &str = "XB";

fn enc(entries: &[Entry<'_>]) -> String {
    let m = multipart_with_boundary(entries, B, &l()).unwrap();
    String::from_utf8(m.body).unwrap()
}

fn text<'a>(name: &'a str, v: &'a str) -> Entry<'a> {
    Entry {
        name,
        value: Value::Text(v),
    }
}

fn file<'a>(name: &'a str, filename: &'a str, ty: &'a str, data: &'a [u8]) -> Entry<'a> {
    Entry {
        name,
        value: Value::File {
            filename,
            content_type: ty,
            data,
        },
    }
}

#[test]
fn multipart_bytes() {
    assert_eq!(enc(&[]), "--XB--\r\n");
    assert_eq!(
        enc(&[text("a", "b")]),
        "--XB\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nb\r\n--XB--\r\n"
    );
    assert_eq!(
        enc(&[text("a", "b"), text("a", "")]),
        "--XB\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nb\r\n\
         --XB\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\n\r\n--XB--\r\n"
    );
    assert_eq!(
        enc(&[file("f", "x.txt", "text/plain", b"hi")]),
        "--XB\r\nContent-Disposition: form-data; name=\"f\"; filename=\"x.txt\"\r\n\
         Content-Type: text/plain\r\n\r\nhi\r\n--XB--\r\n"
    );
    // An empty type, or one with a byte outside U+0020 to U+007E, is a stream.
    for ty in ["", "text/\u{e9}", "a\r\nb: c", "a\u{7f}", "a\tb"] {
        assert_eq!(
            enc(&[file("f", "x", ty, b"")]),
            "--XB\r\nContent-Disposition: form-data; name=\"f\"; filename=\"x\"\r\n\
             Content-Type: application/octet-stream\r\n\r\n\r\n--XB--\r\n",
            "{ty:?}"
        );
    }
    // Text then a file, as a form lists them; UTF-8 on the wire, and bytes of
    // a file as they are.
    let m = multipart_with_boundary(
        &[
            text("n\u{e9}", "v\u{2603}"),
            file("f", "\u{e9}.bin", "a/b", &[0, 255]),
        ],
        B,
        &l(),
    )
    .unwrap();
    let mut want = "--XB\r\nContent-Disposition: form-data; name=\"n\u{e9}\"\r\n\r\nv\u{2603}\r\n\
         --XB\r\nContent-Disposition: form-data; name=\"f\"; filename=\"\u{e9}.bin\"\r\n\
         Content-Type: a/b\r\n\r\n"
        .as_bytes()
        .to_vec();
    want.extend_from_slice(&[0, 255]);
    want.extend_from_slice(b"\r\n--XB--\r\n");
    assert_eq!(m.body, want);
    assert_eq!(m.content_type(), "multipart/form-data; boundary=XB");
}

#[test]
fn names_and_file_names_are_escaped() {
    // `"` is %22, CR is %0D, LF is %0A; a lone CR or LF in a name is first CR LF.
    assert_eq!(
        enc(&[text("a\"b", "")]),
        "--XB\r\nContent-Disposition: form-data; name=\"a%22b\"\r\n\r\n\r\n--XB--\r\n"
    );
    assert_eq!(
        enc(&[text("a\r\nb\nc\rd", "")]),
        "--XB\r\nContent-Disposition: form-data; name=\"a%0D%0Ab%0D%0Ac%0D%0Ad\"\r\n\r\n\r\n--XB--\r\n"
    );
    // A file name is escaped as it is (a lone LF stays one octet: %0A).
    assert_eq!(
        enc(&[file("f", "x\"\r\ny\nz\rw", "a/b", b"")]),
        "--XB\r\nContent-Disposition: form-data; name=\"f\"; filename=\"x%22%0D%0Ay%0Az%0Dw\"\r\n\
         Content-Type: a/b\r\n\r\n\r\n--XB--\r\n"
    );
    // Values: lone CR and LF are CR LF; the rest is as it is, quotes too.
    assert_eq!(
        enc(&[text("a", "x\ny\rz\r\n\"q\"")]),
        "--XB\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nx\r\ny\r\nz\r\n\"q\"\r\n--XB--\r\n"
    );
    // However hostile the name, there is no header line of its making: the
    // only CR LF pairs are the ones this encoder writes.
    let m =
        multipart_with_boundary(&[text("x\r\nContent-Type: evil\r\n\r\n", "v")], B, &l()).unwrap();
    let s = String::from_utf8(m.body).unwrap();
    assert_eq!(s.matches("\r\n").count(), 5, "{s:?}");
    assert!(s.contains("name=\"x%0D%0AContent-Type: evil%0D%0A%0D%0A\""));
}

#[test]
fn the_boundary_and_where_it_may_not_be() {
    let n = [0xab; 16];
    let b = boundary_from_nonce(&n);
    assert_eq!(b, "----KaiFormBoundaryabababababababababababababababab");
    assert_eq!(b.len(), 51);
    let m = multipart(&[text("a", "b")], &n, &l()).unwrap();
    assert_eq!(m.boundary, b);
    assert_eq!(
        m.content_type(),
        format!("multipart/form-data; boundary={b}")
    );
    assert!(m.body.starts_with(format!("--{b}\r\n").as_bytes()));
    assert!(m.body.ends_with(format!("\r\n--{b}--\r\n").as_bytes()));
    // Distinct nonces make distinct boundaries.
    assert_ne!(b, boundary_from_nonce(&[0; 16]));
    // The boundary in a file body, a text value, a name, a file name, a type.
    let inside = format!("x\r\n--{b}\r\ny");
    for e in [
        file("f", "f", "a/b", inside.as_bytes()),
        file("f", "f", "a/b", b.as_bytes()),
        text("a", &inside),
        text(&inside, "v"),
        file("f", &inside, "a/b", b""),
        file("f", "f", &inside.replace("\r\n", " "), b""),
    ] {
        assert_eq!(
            multipart(&[e], &n, &l()),
            Err(Error::BoundaryInBody),
            "{e:?}"
        );
    }
    // Another nonce is fine for the same content.
    assert!(multipart(&[file("f", "f", "a/b", inside.as_bytes())], &[1; 16], &l()).is_ok());
    // A near miss is not it; one split over two entries is not either.
    let almost = &b[..b.len() - 1];
    assert!(multipart(&[file("f", "f", "a/b", almost.as_bytes())], &n, &l()).is_ok());
    assert!(multipart(&[text("a", &b[..20]), text("b", &b[20..])], &n, &l()).is_ok());
    // Overlapping starts of it, then it (the search does not lose its place).
    let tricky = format!("{}{}", &b[..30], b);
    assert_eq!(
        multipart(&[text("a", &tricky)], &n, &l()),
        Err(Error::BoundaryInBody)
    );
    // Boundaries of our own: RFC 2046's characters, 1 to 70, no trailing space.
    for ok in ["a", "A-b_c", "'()+_,-./:=? x", &"a".repeat(70)] {
        assert!(multipart_with_boundary(&[], ok, &l()).is_ok(), "{ok:?}");
    }
    for bad in [
        "",
        &"a".repeat(71),
        "a ",
        "a\"b",
        "a\r\nb",
        "a;b",
        "\u{e9}",
        "a\0",
        "a<b",
    ] {
        assert_eq!(
            multipart_with_boundary(&[], bad, &l()),
            Err(Error::BadBoundary),
            "{bad:?}"
        );
    }
}

#[test]
fn caps_on_fields_and_size() {
    let small = Limits {
        max_fields: 3,
        max_bytes: 64,
    };
    let three = [("a", "1"), ("b", "2"), ("c", "3")];
    assert_eq!(serialize(&three, &small).unwrap(), "a=1&b=2&c=3");
    let four = [("a", "1"), ("b", "2"), ("c", "3"), ("d", "4")];
    assert_eq!(serialize(&four, &small), Err(Error::TooManyFields));
    assert_eq!(submit_urlencoded(&four, &small), Err(Error::TooManyFields));
    assert_eq!(parse(b"a&b&c", &small).unwrap().len(), 3);
    assert_eq!(parse(b"a&b&c&d", &small), Err(Error::TooManyFields));
    // Empty sequences do not count.
    assert_eq!(parse(b"&&a&&b&&c&&", &small).unwrap().len(), 3);
    // Size: the input of a parse, the output of a serialize at its exact edge.
    let edge = Limits {
        max_fields: 10,
        max_bytes: 9,
    };
    assert!(parse(b"aaaa=bbbb", &edge).is_ok());
    assert_eq!(parse(b"aaaa=bbbbb", &edge), Err(Error::TooLarge));
    assert_eq!(serialize(&[("aaaa", "bbbb")], &edge).unwrap(), "aaaa=bbbb");
    assert_eq!(serialize(&[("aaaa", "bbbbb")], &edge), Err(Error::TooLarge));
    // Expansion counts: three octets for each that needs it.
    assert_eq!(
        serialize(
            &[("a", "\u{e9}")],
            &Limits {
                max_fields: 1,
                max_bytes: 8
            }
        )
        .unwrap(),
        "a=%C3%A9"
    );
    assert_eq!(
        serialize(
            &[("a", "\u{e9}")],
            &Limits {
                max_fields: 1,
                max_bytes: 7
            }
        ),
        Err(Error::TooLarge)
    );
    // Multipart: entries, and the whole body, and a part larger than the cap.
    assert_eq!(
        multipart_with_boundary(
            &[text("a", ""), text("b", ""), text("c", ""), text("d", "")],
            B,
            &small
        ),
        Err(Error::TooManyFields)
    );
    let big = vec![b'x'; 100];
    assert_eq!(
        multipart_with_boundary(&[file("f", "f", "a/b", &big)], B, &small),
        Err(Error::TooLarge)
    );
    let exact = multipart_with_boundary(&[text("a", "b")], B, &l())
        .unwrap()
        .body
        .len();
    let at = |n| Limits {
        max_fields: 1,
        max_bytes: n,
    };
    assert!(multipart_with_boundary(&[text("a", "b")], B, &at(exact)).is_ok());
    assert_eq!(
        multipart_with_boundary(&[text("a", "b")], B, &at(exact - 1)),
        Err(Error::TooLarge)
    );
    assert!(multipart_with_boundary(&[], B, &at(8)).is_ok());
    assert_eq!(
        multipart_with_boundary(&[], B, &at(7)),
        Err(Error::TooLarge)
    );
}

#[test]
fn lone_surrogates_come_from_utf16_and_become_fffd() {
    // From &str they cannot exist; from UTF-16 (the DOM's strings) they can.
    assert_eq!(from_utf16(&[0x61, 0xd800, 0x62]), "a\u{fffd}b");
    assert_eq!(from_utf16(&[0xdc00]), "\u{fffd}");
    assert_eq!(from_utf16(&[0xd800, 0xd800]), "\u{fffd}\u{fffd}");
    assert_eq!(from_utf16(&[0xd83d, 0xdca9]), "\u{1f4a9}");
    assert_eq!(from_utf16(&[0xdca9, 0xd83d]), "\u{fffd}\u{fffd}");
    assert_eq!(from_utf16(&[0xd83d]), "\u{fffd}");
    assert_eq!(from_utf16(&[]), "");
    // And so the encoded forms carry U+FFFD, EF BF BD.
    let v = from_utf16(&[0x78, 0xd800]);
    assert_eq!(serialize(&[("a", &v)], &l()).unwrap(), "a=x%EF%BF%BD");
    assert_eq!(enc(&[text("a", &v)]).matches('\u{fffd}').count(), 1);
}

#[test]
fn hostile_and_random_input_ends_in_a_named_result() {
    // 4 MiB of odd input, to the cap, linear and with no panic.
    let n = 4 << 20;
    let hostile: [Vec<u8>; 6] = [
        vec![b'%'; n],
        vec![b'&'; n],
        vec![b'='; n],
        vec![b'+'; n],
        b"%f0%9f".repeat(n / 6),
        b"a=b&".repeat(n / 4),
    ];
    for h in &hostile {
        match parse(
            h,
            &Limits {
                max_fields: 1 << 20,
                max_bytes: 8 << 20,
            },
        ) {
            Ok(v) => assert!(v.len() <= n),
            Err(e) => assert!(matches!(e, Error::TooManyFields | Error::TooLarge)),
        }
    }
    assert_eq!(parse(&hostile[5], &l()), Err(Error::TooManyFields));
    // Random bytes parse to something, whatever they are.
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    for _ in 0..3000 {
        let len = {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % 80) as usize
        };
        let bytes: Vec<u8> = (0..len)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                [
                    b'&', b'=', b'%', b'+', b'a', b'1', 0xff, 0xc3, b'\r', b'\n', b'"',
                ][(seed % 11) as usize]
            })
            .collect();
        let got = parse(&bytes, &l()).unwrap();
        // What was read serializes, and the serializer's output reads back the same.
        let refs: Vec<(&str, &str)> = got.iter().map(|(a, b)| (&**a, &**b)).collect();
        let again = parse(serialize(&refs, &l()).unwrap().as_bytes(), &l()).unwrap();
        // A pair that is empty both sides is dropped by nothing: `=` stays a pair.
        assert_eq!(again, got);
        // Random text as a multipart name, value and file name.
        let s = String::from_utf8_lossy(&bytes).into_owned();
        let m = multipart(&[text(&s, &s), file(&s, &s, &s, &bytes)], &[3; 16], &l()).unwrap();
        assert!(m.body.ends_with(b"--\r\n"));
    }
}
