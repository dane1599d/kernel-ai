//! The Fetch standard's `data:` URL processor and the Infra standard's
//! forgiving-base64, one vector at a time. The vectors are written out here, in
//! the shape of the web-platform-tests `data-urls` and `base64` files, with each
//! expected value worked out from the standards; nothing is fetched.
use webnet::dataurl::{
    DEFAULT_TYPE, Error, MAX_DATA_URL, forgiving_base64, percent_decode, process,
};

fn ok(url: &str) -> (String, Vec<u8>) {
    let d = process(url).unwrap_or_else(|e| panic!("{url:?}: {e:?}"));
    (String::from_utf8(d.mime.serialize()).unwrap(), d.body)
}

const DEF: &str = "text/plain;charset=US-ASCII";

#[test]
fn the_default_type_is_the_standards() {
    assert_eq!(DEFAULT_TYPE, DEF);
    assert_eq!(ok("data:,X"), (DEF.into(), b"X".to_vec()));
}

/// (url, type, body): success.
#[test]
fn data_urls_that_succeed() {
    let t: &[(&str, &str, &[u8])] = &[
        ("data:,X", DEF, b"X"),
        ("data:,", DEF, b""),
        ("data:;base64,WA", DEF, b"X"),
        ("data:text/plain;base64,WA", "text/plain", b"X"),
        ("DATA:TEXT/PLAIN,X", "text/plain", b"X"),
        ("  data:,X  ", DEF, b"X"),
        ("\u{1}\u{1f} data:,X \u{1}", DEF, b"X"),
        ("da\nta:,\tX", DEF, b"X"),
        ("data:,\r\nX\r\n", DEF, b"X"),
        ("data:text/plain;charset=x,X", "text/plain;charset=x", b"X"),
        (
            "data:text/plain;charset=\"x y\",X",
            "text/plain;charset=\"x y\"",
            b"X",
        ),
        ("data:;charset=x,X", "text/plain;charset=x", b"X"),
        ("data:;,X", "text/plain", b"X"),
        ("data:   text/html  ,X", "text/html", b"X"),
        ("data:\u{c}text/html\u{c},X", "%0ctext/html%0c", b"X"),
        ("data:text/plain\u{c},X", "text/plain%0c", b"X"),
        ("data:x/x;base64\u{c},WA", "x/x", b"WA"),
        ("data:x/x;base64\u{c};base64,WA", "x/x", b"X"),
        ("data:text/plain%20,X", "text/plain%20", b"X"),
        ("data:†/†,X", "%e2%80%a0/%e2%80%a0", b"X"),
        ("data:\u{0},%FF", DEF, &[255]),
        ("data:%00,%FF", DEF, &[255]),
        ("data:x/x;base64;charset=x,WA", "x/x;charset=x", b"WA"),
        ("data:;base64;,WA", "text/plain", b"WA"),
        (
            "data:  ;charset=x   ;  base64,WA",
            "text/plain;charset=x",
            b"X",
        ),
        ("data:text/plain;charset =x,X", "text/plain", b"X"),
        (
            "data:text/plain;charset=\"x\",X",
            "text/plain;charset=x",
            b"X",
        ),
        (
            "data:text/plain;CHARSET=\"X\",X",
            "text/plain;charset=X",
            b"X",
        ),
        (
            "data:text/plain;Charset=UTF-8,X",
            "text/plain;charset=UTF-8",
            b"X",
        ),
        // Read as text, not as a serialized URL (see the module doc).
        ("data:/,a/../b", DEF, b"a/../b"),
        ("data:/a,b/./c", DEF, b"b/./c"),
        ("data://h:00080/,X", DEF, b"X"),
        (
            "data:text/html;charset=utf-8;base64 ,PGI+",
            "text/html;charset=utf-8",
            b"<b>",
        ),
        ("data:x/x;base64;base64,WA", "x/x", b"X"),
        ("data:x/x;base64 ;base64,WA", "x/x", b"X"),
        ("data:x/x;BASE64,WA", "x/x", b"X"),
        ("data:x/x; base64,WA", "x/x", b"X"),
        ("data:x/x;   Base64,WA", "x/x", b"X"),
        ("data:x/x;base64x,WA", "x/x", b"WA"),
        ("data:x/x;base 64,WA", "x/x", b"WA"),
        ("data:x/x;base64;x,WA", "x/x", b"WA"),
        ("data:x/x;%62ase64,WA", "x/x", b"WA"),
        ("data:text,X", DEF, b"X"),
        ("data:/,X", DEF, b"X"),
        ("data:text/,X", DEF, b"X"),
        ("data:%2C,X", DEF, b"X"),
        (
            "data:text/plain;charset=é,X",
            "text/plain;charset=%C3%A9",
            b"X",
        ),
        ("data://test/,X", DEF, b"X"),
        ("data://test:80/,X", DEF, b"X"),
        ("data:///,X", DEF, b"X"),
        // Percent-decoding.
        ("data:,%58%5a%7A", DEF, b"XZz"),
        ("data:,%", DEF, b"%"),
        ("data:,%5", DEF, b"%5"),
        ("data:,%zz", DEF, b"%zz"),
        ("data:,%%58", DEF, b"%X"),
        ("data:,%5g", DEF, b"%5g"),
        ("data:,%ff", DEF, &[255]),
        ("data:,%00", DEF, &[0]),
        ("data:,é", DEF, &[195, 169]),
        ("data:,\u{1}x", DEF, &[1, 120]),
        ("data:,x\u{1}", DEF, b"x"),
        ("data:,a b", DEF, b"a b"),
        // The fragment goes; the query stays, as part of the body.
        ("data:,a#b", DEF, b"a"),
        ("data:,a%23b", DEF, b"a#b"),
        ("data:,a?b", DEF, b"a?b"),
        ("data:,a?b#c", DEF, b"a?b"),
        // More commas belong to the body.
        ("data:,a,b", DEF, b"a,b"),
        ("data:text/plain;a=\",\"", "text/plain;a=\"\"", b"\""),
        // Base64 after percent-decoding.
        ("data:;base64,%57%41", DEF, b"X"),
        ("data:;base64,W%0aA", DEF, b"X"),
        ("data:;base64,W A", DEF, b"X"),
        ("data:;base64,WA==", DEF, b"X"),
        ("data:;base64,", DEF, b""),
        ("data:;base64,  ", DEF, b""),
        ("data:;base64,%2B%2F%2B%2F", DEF, &[251, 255, 191]),
    ];
    for (url, ty, body) in t {
        assert_eq!(ok(url), ((*ty).into(), body.to_vec()), "{url:?}");
    }
}

#[test]
fn data_urls_that_fail() {
    let t = [
        ("", Error::NotData),
        ("data", Error::NotData),
        ("dat:,X", Error::NotData),
        ("text/plain,X", Error::NotData),
        ("http://a.example/,x", Error::NotData),
        (" ,data:,X", Error::NotData),
        ("data:", Error::NoComma),
        ("data:text/plain", Error::NoComma),
        ("data:text/plain;base64", Error::NoComma),
        ("data:x#,y", Error::NoComma),
        ("data://test:test/,X", Error::BadUrl),
        ("data://te st/,X", Error::BadUrl),
        ("data://test:99999/,X", Error::BadUrl),
        ("data://[/,X", Error::BadUrl),
        ("data://@/,X", Error::BadUrl),
        ("data:;base64,W", Error::BadBase64),
        ("data:;base64,=", Error::BadBase64),
        ("data:;base64,WA=", Error::BadBase64),
        ("data:;base64,WA===", Error::BadBase64),
        ("data:;base64,W=A=", Error::BadBase64),
        ("data:;base64,é", Error::BadBase64),
        ("data:;base64,W\u{b}A", Error::BadBase64),
        ("data:;base64,%00", Error::BadBase64),
        ("data:;base64,-_", Error::BadBase64),
    ];
    for (url, e) in t {
        assert_eq!(process(url).err(), Some(e), "{url:?}");
    }
}

/// (input, output): the forgiving-base64 vectors.
#[test]
fn forgiving_base64_vectors() {
    let t: &[(&str, Option<&[u8]>)] = &[
        ("", Some(b"")),
        ("abcd", Some(&[105, 183, 29])),
        ("ab = =", Some(&[105])),
        ("ab\u{1f600}", None),
        ("/A", Some(&[252])),
        ("AAA/", Some(&[0, 0, 63])),
        (" abcd", Some(&[105, 183, 29])),
        ("abcd ", Some(&[105, 183, 29])),
        (" abcd===", None),
        ("abcd=", None),
        ("abcd==", None),
        ("abcd===", None),
        ("abcd====", None),
        ("abcde", None),
        ("abcdef", Some(&[105, 183, 29, 121])),
        ("abcdef=", None),
        ("abcdef==", Some(&[105, 183, 29, 121])),
        ("abcdef===", None),
        ("abcdefg", Some(&[105, 183, 29, 121, 248])),
        ("abcdefg=", Some(&[105, 183, 29, 121, 248])),
        ("abcdefg==", None),
        ("a", None),
        ("ab", Some(&[105])),
        ("abc", Some(&[105, 183])),
        ("ab==", Some(&[105])),
        ("ab=", None),
        ("abc=", Some(&[105, 183])),
        ("abc==", None),
        ("a===", None),
        ("=", None),
        ("==", None),
        ("===", None),
        ("====", None),
        ("a=bc", None),
        ("ab=c", None),
        ("=abc", None),
        ("\t\n\u{c}\r ab==", Some(&[105])),
        ("a\tb\nc\u{c}d\r ", Some(&[105, 183, 29])),
        ("ab\u{b}cd", None),
        ("ab\u{a0}cd", None),
        ("ab\u{3000}cd", None),
        ("ab\u{3001}cd", None),
        ("ab\u{0}cd", None),
        ("+/+/", Some(&[251, 255, 191])),
        ("-_-_", None),
        ("ab.d", None),
        ("ab*d", None),
        ("é", None),
    ];
    for (input, want) in t {
        assert_eq!(
            forgiving_base64(input.as_bytes()).as_deref(),
            *want,
            "{input:?}"
        );
    }
}

/// Every length from 0 to 40 round-trips through a plain encoder.
#[test]
fn forgiving_base64_round_trips() {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    for n in 0..=40usize {
        let data: Vec<u8> = (0..n).map(|i| (i * 37 + 11) as u8).collect();
        let mut enc = Vec::new();
        for c in data.chunks(3) {
            let v = c.iter().fold(0u32, |a, &b| a << 8 | u32::from(b)) << (8 * (3 - c.len()));
            for k in 0..=c.len() {
                enc.push(A[(v >> (18 - 6 * k) & 63) as usize]);
            }
            enc.resize(enc.len() + 3 - c.len(), b'=');
        }
        assert_eq!(enc.len() % 4, 0);
        assert_eq!(
            forgiving_base64(&enc).as_deref(),
            Some(data.as_slice()),
            "{n}"
        );
        let bare: Vec<u8> = enc.iter().copied().filter(|&b| b != b'=').collect();
        assert_eq!(
            forgiving_base64(&bare).as_deref(),
            Some(data.as_slice()),
            "{n}"
        );
    }
}

#[test]
fn percent_decode_alone() {
    assert_eq!(percent_decode(b"%41%4a%4A%"), b"AJJ%");
    assert_eq!(percent_decode(b"%%%"), b"%%%");
    assert_eq!(percent_decode(b""), b"");
}

#[test]
fn the_size_cap() {
    let head = "data:,";
    let at = format!("{head}{}", "a".repeat(MAX_DATA_URL - head.len()));
    assert_eq!(at.len(), MAX_DATA_URL);
    let d = process(&at).unwrap();
    assert_eq!(d.body.len(), MAX_DATA_URL - head.len());
    assert_eq!(process(&format!("{at}a")).err(), Some(Error::TooLong));
    // The cap is on the whole text, before any of it is read.
    assert_eq!(
        process(&format!("{}{}", "x".repeat(MAX_DATA_URL), "data:,")).err(),
        Some(Error::TooLong)
    );
    assert_eq!(
        process(&format!("data:;base64,{}", "A".repeat(MAX_DATA_URL))).err(),
        Some(Error::TooLong)
    );
}

#[test]
fn big_and_odd_inputs_stay_linear_and_never_panic() {
    let n = 4 << 20;
    // Percent signs of every kind.
    for unit in ["%", "%%", "%4", "%41", "%zz", "% ", "%\u{e9}"] {
        let url = format!("data:,{}", unit.repeat(n / unit.len()));
        let d = process(&url).unwrap();
        assert!(d.body.len() <= url.len());
    }
    // Base64 with white space everywhere, and with a bad byte at the very end.
    let ws = "A \t\n\u{c}\rA".repeat(n / 8);
    let d = process(&format!("data:;base64,{ws}")).unwrap();
    assert_eq!(d.body.len(), n / 8 * 2 * 6 / 8);
    assert_eq!(
        process(&format!("data:;base64,{}!", "A".repeat(n - 1))).err(),
        Some(Error::BadBase64)
    );
    // A type that never ends, one made of semicolons, one of parameters.
    assert_eq!(
        process(&format!("data:{}", "t/".repeat(n / 2))).err(),
        Some(Error::NoComma)
    );
    for ty in [
        ";".repeat(n),
        ";a=b".repeat(n / 4),
        ";a=\"".repeat(n / 4),
        format!("text/plain{}", ";\\\"=".repeat(n / 4)),
        "/".repeat(n),
        " ".repeat(n),
        "\u{e9}".repeat(n / 2),
    ] {
        let d = process(&format!("data:{ty},X")).unwrap();
        assert_eq!(d.body, b"X");
    }
    // Hundreds of thousands of `;base6` and `#`.
    let d = process(&format!("data:{},X", ";base6".repeat(n / 6))).unwrap();
    assert_eq!(d.body, b"X");
    let d = process(&format!("data:,X{}", "#".repeat(n))).unwrap();
    assert_eq!(d.body, b"X");
    // A long authority.
    assert_eq!(
        process(&format!("data://{}/,X", "a".repeat(n))).err(),
        Some(Error::BadUrl)
    );
}

/// Random URLs built from the pieces that matter: nothing panics, the body is
/// never longer than the input, and a base64 body is at most three quarters of
/// its text. Most start with `data:`, and many carry `;base64,`.
#[test]
fn random_urls() {
    let ty = [
        ";",
        " ",
        "text/plain",
        "x/x",
        "charset=",
        "\"",
        "\\",
        "\u{c}",
        "é",
        "%",
        "=",
        "?",
        "/",
        "//",
        "[",
        ":",
        "@",
        "BASE64",
        "base64",
        "\u{0}",
        "\t",
    ];
    let body = [
        "%", "%4", "%41", "%2B", "=", "==", "A", "WA", "ab", "+", "/", " ", "\n", "\u{c}", "é",
        "#", "?", ",", "-",
    ];
    let mut x = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let (mut b64_ok, mut b64_bad, mut plain_ok) = (0, 0, 0);
    for _ in 0..50_000 {
        let mut s = String::from(["data:", "DATA:", "data:", "da:", ""][(next() % 5) as usize]);
        for _ in 0..(next() % 5) {
            s.push_str(ty[(next() % ty.len() as u64) as usize]);
        }
        let b64 = next() % 3 != 0;
        if b64 {
            s.push_str([";base64,", ";BASE64,", "; base64,"][(next() % 3) as usize]);
        } else {
            s.push(',');
        }
        let head = s.len();
        for _ in 0..(next() % 10) {
            s.push_str(body[(next() % body.len() as u64) as usize]);
        }
        match process(&s) {
            Ok(d) => {
                assert!(d.body.len() <= s.len(), "{s:?}");
                assert!(!d.mime.type_().is_empty() && !d.mime.subtype().is_empty());
                if b64 {
                    assert!(d.body.len() <= (s.len() - head) * 3 / 4, "{s:?}");
                    b64_ok += 1;
                } else {
                    plain_ok += 1;
                }
            }
            Err(Error::BadBase64) => b64_bad += 1,
            Err(_) => {}
        }
    }
    assert!(b64_ok > 1000 && b64_bad > 1000 && plain_ok > 1000);
}

#[test]
fn the_authority_and_the_type_are_bounded_before_they_are_copied() {
    let host = |n: usize| format!("data://{}/,X", "a".repeat(n));
    assert!(process(&host(webnet::origin::MAX_URL - 7)).is_ok());
    assert_eq!(
        process(&host(webnet::origin::MAX_URL - 6)).err(),
        Some(Error::BadUrl)
    );
    // A type as long as the cap, of bytes that each become three: read, bounded.
    let ty = "\u{e9}".repeat((MAX_DATA_URL - 8) / 2);
    let d = process(&format!("data:{ty},X")).unwrap();
    assert_eq!(d.mime.serialize(), DEF.as_bytes());
    let d = process(&format!("data:;{ty},X")).unwrap();
    assert_eq!(d.body, b"X");
}

#[test]
fn a_type_cut_at_the_mime_cap_is_read_unless_its_subtype_runs_past_it() {
    let max = kaisniff::Limits::default().max_mime;
    // Padding then another byte, no `;`: the whole type does not parse, so it
    // is the default (it used to be text/html, read from the cut).
    let u = format!("data:text/html{}x,B", " ".repeat(5000));
    assert_eq!(ok(&u), (DEF.into(), b"B".to_vec()));
    // Padding then a `;` is the standard's type (its parameters are past what
    // is read), and so is padding alone.
    let u = format!("data:text/html{};charset=x,B", " ".repeat(5000));
    assert_eq!(ok(&u), ("text/html".into(), b"B".to_vec()));
    let u = format!("data:text/html{},B", " ".repeat(5000));
    assert_eq!(ok(&u), ("text/html".into(), b"B".to_vec()));
    // A `;` before, at and after the end of the cut (`data:` is not in the
    // type) keeps the type.
    for at in [max - 2, max - 1, max, max + 1, max + 100] {
        let mut t = String::from("text/html");
        t.push_str(&" ".repeat(at - t.len()));
        t.push_str(";charset=x");
        let (m, b) = ok(&format!("data:{t},B"));
        assert_eq!(b, b"B");
        assert!(m.starts_with("text/html"), "; at byte {at}: {m}");
    }
    // Any other byte first past the cut is the default, a control one too.
    for tail in ["x", "x;a=b", "/", "\u{e9}", "\u{c}"] {
        let u = format!("data:text/html{}{tail},B", " ".repeat(5000));
        assert_eq!(ok(&u).0, DEF, "{tail:?}");
    }
    // A long parameter tail after an early `;` keeps the type and the
    // parameters that fit.
    let u = format!("data:text/html;charset=x;y={},B", "a".repeat(9000));
    let m = ok(&u).0;
    assert!(
        m.starts_with("text/html;charset=x;y=aaaa"),
        "{}",
        &m[..m.len().min(40)]
    );
    assert!(m.len() <= 4096);
}
