//! Input that lies: a named error, a refused parameter, or the standard's
//! answer, never a panic.

mod common;
use common::*;
use kaisniff::{Error, ExtCheck, Limits, Mime, Verdict, check_extension, refine_zip, sniff};

fn samples() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("png", png()),
        ("jpeg", jpeg()),
        ("gif", gif()),
        ("webp", webp()),
        ("bmp", bmp()),
        ("ico", ico()),
        ("pdf", pdf()),
        ("flac", flac()),
        ("ogg", ogg()),
        ("webm", webm()),
        ("mp4", mp4()),
        ("wav", wav()),
        ("aiff", aiff()),
        ("avi", avi()),
        ("midi", midi()),
        ("mp3", mp3_frames()),
        ("gzip", gzip()),
        ("rar", rar()),
        ("ttf", ttf()),
        ("eot", eot([0, 0, 1])),
        ("odt", odf("application/vnd.oasis.opendocument.text")),
        ("docx", ooxml("word")),
        ("html", b" \n<!DOCTYPE HTML><html>".to_vec()),
        ("xml", b"<?xml version=\"1.0\"?><a/>".to_vec()),
        ("text", b"hello world\n".to_vec()),
    ]
}

const TYPES: [Option<&str>; 8] = [
    None,
    Some("image/png"),
    Some("audio/mpeg"),
    Some("text/plain"),
    Some("text/plain; charset=UTF-8"),
    Some("text/html"),
    Some("application/octet-stream"),
    Some("*/*"),
];

#[test]
fn every_prefix_of_every_file() {
    for (name, bytes) in samples() {
        for n in 0..=bytes.len() {
            for ct in TYPES {
                for nosniff in [false, true] {
                    let v = sniff(&bytes[..n], ct.map(str::as_bytes), nosniff, &l());
                    assert!(v.essence().contains('/'), "{name} {n}");
                }
            }
        }
    }
    // An empty header is text, a header of one byte is as well or binary.
    assert_eq!(unknown(b""), "text/plain");
    assert_eq!(unknown(b"\0"), "application/octet-stream");
    // A signature short by a byte is not the type.
    for (name, bytes) in samples() {
        if matches!(
            name,
            "html" | "xml" | "text" | "mp3" | "docx" | "odt" | "eot" | "ttf"
        ) {
            continue;
        }
        let first = unknown(&bytes);
        let head: usize = match name {
            "png" => 8,
            "jpeg" => 3,
            "gif" | "gzip" => 6.min(3 + 3 * usize::from(name == "gif")),
            "webp" => 14,
            "flac" => 4,
            "ogg" => 5,
            "pdf" => 5,
            "bmp" => 2,
            "ico" => 4,
            "rar" => 7,
            "wav" | "avi" | "aiff" => 12,
            "midi" => 8,
            _ => continue,
        };
        assert_ne!(unknown(&bytes[..head - 1]), first, "{name}");
    }
}

#[test]
fn every_byte_changed() {
    for (name, bytes) in samples() {
        for at in 0..bytes.len().min(80) {
            for how in [0x00u8, 0xff, 0x80, 0x20, b'<', 0x1a, 0x01] {
                let mut b = bytes.clone();
                b[at] = how;
                for ct in TYPES {
                    let v = sniff(&b, ct.map(str::as_bytes), false, &l());
                    assert!(!v.essence().is_empty(), "{name} {at}");
                }
            }
        }
    }
}

fn rng(seed: u64) -> impl FnMut() -> u64 {
    let mut s = seed;
    move || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s
    }
}

fn ceiling_types() -> Vec<String> {
    let many: String = (0..70).map(|i| format!(";p{i}=v")).collect();
    vec![
        format!("text/plain{many}"),
        format!("image/png{many}"),
        format!("text/plain{}", " ".repeat(5000)),
        format!("image/png;c={}", "v".repeat(5000)),
    ]
}

#[test]
fn random_bytes_keep_the_rules() {
    let mut next = rng(0x9e37_79b9_7f4a_7c15);
    let heads: Vec<Vec<u8>> = samples()
        .into_iter()
        .map(|(_, b)| b[..b.len().min(12)].to_vec())
        .collect();
    for i in 0..60_000 {
        let len = (next() % 80) as usize;
        let mut b: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        // Half begin like a real file.
        if i % 2 == 0 {
            let h = &heads[(next() as usize) % heads.len()];
            for (d, s) in b.iter_mut().zip(h) {
                *d = *s;
            }
        }
        // An image is only ever sniffed to an image.
        let v = sniff(&b, Some(b"image/webp"), false, &l());
        assert!(v.essence().starts_with("image/"), "{b:?}");
        // The Apache four never give HTML, script or anything but text or binary.
        for ct in ["text/plain", "text/plain; charset=UTF-8"] {
            let e = sniff(&b, Some(ct.as_bytes()), false, &l()).essence();
            assert!(
                e == "text/plain" || e == "application/octet-stream",
                "{b:?} {e}"
            );
        }
        // Other text/plain is not sniffed at all.
        assert!(matches!(
            sniff(&b, Some(b"text/plain;charset=x"), false, &l()),
            Verdict::Supplied(_)
        ));
        // nosniff: a supplied type is as it was, and nothing scriptable
        // comes from an unknown one.
        assert!(matches!(
            sniff(&b, Some(b"image/png"), true, &l()),
            Verdict::Supplied(_)
        ));
        let e = sniff(&b, None, true, &l()).essence();
        assert!(
            !matches!(
                e.as_str(),
                "text/html" | "text/xml" | "application/pdf" | "application/postscript"
            ),
            "{b:?}"
        );
        // A type that is not unknown, an image or a sound is left alone.
        assert!(matches!(
            sniff(&b, Some(b"application/x-foo"), false, &l()),
            Verdict::Supplied(_)
        ));
        // Our own ceilings are no way to script: the same types, padded past
        // `max_mime` or with more parameters than `max_params`, and a
        // scriptable header, are never HTML or XML.
        let mut head = b"<html>".to_vec();
        head.extend(&b);
        for ct in ceiling_types().iter().filter(|_| i % 50 == 0) {
            let e = sniff(&head, Some(ct.as_bytes()), false, &l()).essence();
            assert!(
                !matches!(e.as_str(), "text/html" | "text/xml"),
                "{head:?} {e}"
            );
        }
        // And whatever it is is a type.
        assert!(sniff(&b, None, false, &l()).essence().contains('/'));
    }
}

#[test]
fn mime_bytes_never_panic_and_write_back_the_same() {
    let mut next = rng(0xdead_beef_1234_5678);
    let alphabet = b"abAB09/;=\"\\ \t\r\n!#()*,:<>@[]{}\x00\x01\x7f\x80\xe9\xff-._~'`|^&%$+";
    let (mut ok, mut failed) = (0, 0);
    for _ in 0..80_000 {
        let len = (next() % 60) as usize;
        let mut b: Vec<u8> = (0..len)
            .map(|_| alphabet[(next() as usize) % alphabet.len()])
            .collect();
        // Most begin as a type, so that the parameters get their turn.
        if !next().is_multiple_of(4) {
            b.splice(0..0, *b"t/s;");
        }
        match Mime::parse(&b, &l()) {
            Ok(m) => {
                ok += 1;
                let again = Mime::parse(&m.serialize(), &l()).unwrap();
                assert_eq!(again.essence(), m.essence(), "{b:?}");
                assert_eq!(again.params(), m.params(), "{b:?}");
                assert_eq!(again.dropped, 0, "{b:?}");
                // What was kept is clean.
                for p in m.params() {
                    assert!(!p.name.is_empty() && p.name == p.name.to_ascii_lowercase());
                    assert!(
                        p.value
                            .iter()
                            .all(|&c| c == b'\t' || (0x20..0x7f).contains(&c) || c >= 0x80)
                    );
                }
            }
            Err(_) => failed += 1,
        }
    }
    assert!(ok > 1000 && failed > 1000, "{ok} {failed}");
}

#[test]
fn badly_quoted_and_repeated_parameters() {
    let p = |s: &str| Mime::parse(s.as_bytes(), &l()).unwrap();
    // A quote that never closes eats the rest, `;` included.
    let m = p("a/b;c=\"x;d=e");
    assert_eq!((m.params().len(), m.param("c")), (1, Some(&b"x;d=e"[..])));
    // A quote in the middle of a bare value is a byte of it.
    assert_eq!(p("a/b;c=x\"y").param("c"), Some(&b"x\"y"[..]));
    // Escapes: a backslash before anything is that thing.
    assert_eq!(p("a/b;c=\"\\x\\\\\\\"\"").param("c"), Some(&b"x\\\""[..]));
    // Many quotes, and repeats of a name in every case.
    let m = p("a/b;c=\"1\";C=\"2\";c=3;\"c\"=4");
    assert_eq!(m.params().len(), 1);
    assert_eq!(m.dropped, 3);
    // Only the first of a repeated name is read even when it is the bad one's
    // twin: a dropped first leaves the name free.
    let m = p("a/b;c=;c=2");
    assert_eq!(m.param("c"), Some(&b"2"[..]));
    // Control bytes in a value drop it, and the name free.
    let m = p("a/b;c=\x01;c=ok");
    assert_eq!(m.param("c"), Some(&b"ok"[..]));
    // A value with NUL, DEL; a name with them.
    for s in [
        "a/b;c=\x00",
        "a/b;c=\x7f",
        "a/b;\x00=c",
        "a/b;c\x7f=d",
        "a/b;é=d",
    ] {
        let m = p(s);
        assert!(m.params().is_empty() && m.dropped == 1, "{s:?}");
    }
    // Equals signs inside a bare value belong to it.
    assert_eq!(p("a/b;c=d=e").param("c"), Some(&b"d=e"[..]));
    // A `;` inside quotes does not end the value.
    assert_eq!(p("a/b;c=\";;;\";d=e").params().len(), 2);
}

#[test]
fn over_long_essences_and_parameter_floods() {
    let limit = l().max_mime;
    let a = "a".repeat(limit - 2);
    assert!(Mime::parse(format!("{a}/b").as_bytes(), &l()).is_ok());
    assert_eq!(
        Mime::parse(format!("{a}c/b").as_bytes(), &l()),
        Err(Error::TooLong)
    );
    assert_eq!(
        Mime::parse(&vec![b'/'; limit + 1], &l()),
        Err(Error::TooLong)
    );
    // Padding is not an essence, but it is not a reason to fail either.
    assert_eq!(Mime::parse(&vec![b' '; limit + 1], &l()), Err(Error::Empty));
    let huge = vec![b'a'; 10 << 20];
    assert_eq!(Mime::parse(&huge, &l()), Err(Error::TooLong));
    // A type that long is fine up to the cap; its sniffing is a plain lookup.
    let ct = format!("{a}/b");
    assert_eq!(
        sniff(b"x", Some(ct.as_bytes()), false, &l())
            .essence()
            .len(),
        limit - 2 + 2
    );
    // A flood of `;` is dropped, and so are distinct names past the cap.
    let flood = format!("a/b{}", ";".repeat(limit - 3));
    let m = Mime::parse(flood.as_bytes(), &l()).unwrap();
    assert!(m.params().is_empty());
    let many: String = (0..100).map(|i| format!(";p{i}=v")).collect();
    let m = Mime::parse(format!("a/b{many}").as_bytes(), &l()).unwrap();
    assert_eq!((m.params().len(), m.dropped), (64, 36));
    // The same name over and over keeps one.
    let rep = format!("a/b{}", ";c=1".repeat(1000));
    let m = Mime::parse(rep.as_bytes(), &l()).unwrap();
    assert_eq!((m.params().len(), m.dropped), (1, 999));
    // A ceiling the caller sets.
    let tiny = Limits { max_mime: 3, ..l() };
    assert_eq!(Mime::parse(b"a/bc", &tiny), Err(Error::TooLong));
    assert!(sniff(&png(), Some(b"a/bc"), false, &tiny).essence() == "image/png");
}

#[test]
fn zip_headers_that_lie() {
    let base = zip_entry("[Content_Types].xml", b"<Types/>");
    let word = zip_entry("word/document.xml", b"x");
    let mut z = base.clone();
    z.extend(&word);
    assert!(refine_zip(&z, &l()).is_some());
    // Every cut.
    for n in 0..z.len() {
        let _ = refine_zip(&z[..n], &l());
    }
    // Sizes and lengths that point past the bytes or wrap.
    for (at, val) in [(18usize, u32::MAX), (18, 1 << 31)] {
        let mut b = z.clone();
        b[at..at + 4].copy_from_slice(&val.to_le_bytes());
        assert_eq!(refine_zip(&b, &l()), None, "{at}");
    }
    for field in [26usize, 28] {
        let mut b = z.clone();
        b[field..field + 2].copy_from_slice(&u16::MAX.to_le_bytes());
        assert_eq!(refine_zip(&b, &l()), None, "{field}");
    }
    // An entry whose size is 0 and has a data descriptor flag, and one that
    // is just a long run of empty entries (the walk stops at the ceiling).
    let empty = zip_entry("x", b"");
    let run: Vec<u8> = (0..500).flat_map(|_| empty.clone()).collect();
    assert_eq!(refine_zip(&run, &l()), None);
    let mut ct_then_many = base.clone();
    for _ in 0..100 {
        ct_then_many.extend(&empty);
    }
    ct_then_many.extend(&word);
    assert_eq!(refine_zip(&ct_then_many, &l()), None);
    // A mimetype entry too big, compressed, or cut short.
    let mut m = odf("application/vnd.oasis.opendocument.text");
    m[8] = 8;
    assert_eq!(refine_zip(&m, &l()), None);
    let mut m = odf("application/vnd.oasis.opendocument.text");
    m[18..22].copy_from_slice(&200u32.to_le_bytes());
    assert_eq!(refine_zip(&m, &l()), None);
    // The ceiling on bytes read.
    let tight = Limits { max_zip: 40, ..l() };
    assert_eq!(refine_zip(&z, &tight), None);
}

#[test]
fn ebml_headers_that_lie() {
    let good = ebml("webm");
    assert_eq!(unknown(&good), "video/webm");
    // Every cut and every byte of the header changed.
    for n in 0..good.len() {
        let _ = unknown(&good[..n]);
    }
    for at in 4..good.len().min(48) {
        for how in [0u8, 0x01, 0x7f, 0x80, 0xff, 0x42, 0x82] {
            let mut b = good.clone();
            b[at] = how;
            let _ = unknown(&b);
        }
    }
    // Sizes that are huge, lengths of eight bytes and none.
    for hdr in [
        vec![
            0x1a, 0x45, 0xdf, 0xa3, 0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        ],
        vec![0x1a, 0x45, 0xdf, 0xa3, 0x00],
        vec![0x1a, 0x45, 0xdf, 0xa3, 0x80],
        vec![0x1a, 0x45, 0xdf, 0xa3],
        vec![0x1a, 0x45, 0xdf, 0xa3, 0x84, 0x42, 0x82, 0xff, 0xff],
        vec![
            0x1a, 0x45, 0xdf, 0xa3, 0x88, 0x42, 0x82, 0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
            0xff, b'w',
        ],
        vec![0x1a, 0x45, 0xdf, 0xa3, 0x84, 0x00, 0x82, 0x84, b'w'],
    ] {
        assert_ne!(unknown(&hdr), "video/webm", "{hdr:?}");
    }
}

#[test]
fn file_names_that_lie() {
    for name in [
        "\0.png",
        "a\0.png",
        "é.png",
        ".png\0",
        "a.\u{202e}gnp",
        "a.png\n",
        "a.p\u{6e}g",
        "\u{ff0e}png",
    ] {
        let c = check_extension(name, "image/png");
        assert!(
            matches!(c, ExtCheck::Agrees | ExtCheck::Unknown),
            "{name:?}: {c:?}"
        );
    }
    assert_eq!(check_extension("a.png\n", "image/png"), ExtCheck::Unknown);
    assert_eq!(check_extension("é.png", "image/png"), ExtCheck::Agrees);
    assert_eq!(
        check_extension(&"a.".repeat(1 << 18), "image/png"),
        ExtCheck::Unknown
    );
    assert_eq!(
        check_extension(&format!("{}.png", "a".repeat(1 << 20)), "image/png"),
        ExtCheck::Agrees
    );
    // A double extension is the last one.
    assert_eq!(check_extension("a.png.exe", "image/png"), ExtCheck::Unknown);
    assert_eq!(check_extension("a.exe.png", "image/png"), ExtCheck::Agrees);
    assert_eq!(
        check_extension("a.exe.png", "application/zip"),
        ExtCheck::Disagrees {
            expected: "image/png"
        }
    );
}
