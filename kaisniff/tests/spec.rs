//! The standard's tables row by row, the algorithm's rules, and one sample of
//! each merged format.

mod common;
use common::*;
use kaisniff::{
    ExtCheck, Reader, Verdict, check_extension, parse_nosniff, reader_for, refine_zip, sniff,
    sniff_font,
};

#[test]
fn image_rows() {
    let rows: Vec<(Vec<u8>, &str)> = vec![
        (vec![0, 0, 1, 0], "image/x-icon"),
        (vec![0, 0, 2, 0], "image/x-icon"),
        (b"BM".to_vec(), "image/bmp"),
        (b"GIF87a".to_vec(), "image/gif"),
        (b"GIF89a".to_vec(), "image/gif"),
        (b"RIFF\x01\x02\x03\x04WEBPVP".to_vec(), "image/webp"),
        (
            vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a],
            "image/png",
        ),
        (vec![0xff, 0xd8, 0xff], "image/jpeg"),
    ];
    for (bytes, mime) in &rows {
        assert_eq!(unknown(bytes), *mime, "{bytes:?}");
        // As another image type, it is what the bytes say.
        for supplied in ["image/png", "image/jpeg", "image/gif", "image/x-unknown"] {
            assert_eq!(with(bytes, supplied), *mime, "{supplied}");
        }
        // One byte short is not the row.
        let short = &bytes[..bytes.len() - 1];
        assert_ne!(unknown(short), *mime, "{short:?}");
    }
    // Not WebP without the VP; not PNG with a wrong byte.
    assert_ne!(unknown(b"RIFF\0\0\0\0WEBPVQ"), "image/webp");
    assert_ne!(
        unknown(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0b]),
        "image/png"
    );
    // A supplied image whose bytes are no image stays as supplied.
    assert!(is_supplied(b"not an image at all", "image/png", false));
    assert!(is_supplied(&png(), "image/svg+xml", false));
    assert_eq!(with(&png(), "image/svg+xml"), "image/svg+xml");
}

#[test]
fn audio_video_rows() {
    let rows: Vec<(Vec<u8>, &str)> = vec![
        (aiff(), "audio/aiff"),
        (mp3_id3(), "audio/mpeg"),
        (ogg(), "application/ogg"),
        (midi(), "audio/midi"),
        (avi(), "video/avi"),
        (wav(), "audio/wave"),
        (flac(), "audio/flac"),
        (mp4(), "video/mp4"),
        (webm(), "video/webm"),
        (mp3_frames(), "audio/mpeg"),
    ];
    for (bytes, mime) in &rows {
        assert_eq!(unknown(bytes), *mime, "{mime}");
        // From another sound or video type, and from `application/ogg`.
        for supplied in ["audio/x-foo", "video/x-foo", "application/ogg"] {
            assert_eq!(with(bytes, supplied), *mime, "{supplied}");
        }
        // Never from a type that is not one of those.
        assert!(is_supplied(bytes, "application/x-foo", false), "{mime}");
        assert!(is_supplied(bytes, "image/png", false), "{mime}");
    }
    // The Ogg row wants the NUL; the MIDI one the whole header.
    assert_ne!(unknown(b"OggS\x01"), "application/ogg");
    assert_ne!(unknown(b"MThd\0\0\0\x05"), "audio/midi");
    // MP4: brands past the first four count; a size that is no multiple of 4,
    // or past the bytes, does not.
    let mut m = vec![0, 0, 0, 28];
    m.extend(b"ftypisom\0\0\0\0isomiso2mp41");
    assert_eq!(unknown(&m), "video/mp4");
    let mut bad = m.clone();
    bad[3] = 26;
    assert_ne!(unknown(&bad), "video/mp4");
    let mut bad = m.clone();
    bad[3] = 100;
    assert_ne!(unknown(&bad), "video/mp4");
    let mut other = m.clone();
    other[24..28].copy_from_slice(b"iso3");
    assert_ne!(unknown(&other), "video/mp4");
    // WebM wants the doctype; Matroska is not it.
    assert_ne!(unknown(&ebml("matroska")), "video/webm");
    assert_ne!(unknown(&ebml("webx")), "video/webm");
}

#[test]
fn mp3_frames_are_checked() {
    let two = mp3_frames();
    assert_eq!(unknown(&two), "audio/mpeg");
    // The next header is there and wrong.
    let mut bad = two.clone();
    bad[417] = 0;
    assert_ne!(unknown(&bad), "audio/mpeg");
    // Reserved version, layer 2, bitrate 0 and 15, sample rate 3.
    for (b1, b2) in [
        (0xe9, 0x90),
        (0xfd, 0x90),
        (0xfb, 0x00),
        (0xfb, 0xf0),
        (0xfb, 0x9c),
        (0x1b, 0x90),
    ] {
        let mut f = vec![0xff, b1, b2, 0];
        f.extend(vec![0; 600]);
        assert_ne!(unknown(&f), "audio/mpeg", "{b1:x} {b2:x}");
    }
    // MPEG 2 and 2.5 frames.
    for (b1, len) in [
        (0xf3u8, 72 * 64 * 1000 / 22050),
        (0xe3, 72 * 64 * 1000 / 11025),
    ] {
        let mut f = Vec::new();
        for _ in 0..2 {
            f.extend([0xff, b1, 0x80, 0]);
            f.extend(vec![0u8; len as usize - 4]);
        }
        assert_eq!(unknown(&f), "audio/mpeg", "{b1:x}");
    }
}

#[test]
fn archive_and_font_rows() {
    assert_eq!(unknown(&[0x1f, 0x8b, 0x08]), "application/x-gzip");
    assert_eq!(unknown(&[0x1f, 0x8b, 0x09]), "application/octet-stream");
    assert_eq!(unknown(b"PK\x03\x04"), "application/zip");
    assert_eq!(unknown(b"PKab"), "text/plain");
    assert_eq!(unknown(b"Rar!\x1a\x07\x00"), "application/x-rar-compressed");
    for (bytes, mime) in [
        (ttf(), "font/ttf"),
        (otf(), "font/otf"),
        (ttc(), "font/collection"),
        (woff(), "font/woff"),
        (woff2(), "font/woff2"),
        (eot([0, 0, 1]), "application/vnd.ms-fontobject"),
        (eot([1, 0, 2]), "application/vnd.ms-fontobject"),
        (eot([2, 0, 2]), "application/vnd.ms-fontobject"),
    ] {
        assert_eq!(sniff_font(&bytes, &l()), Some(mime), "{mime}");
        assert_eq!(unknown(&bytes), mime, "{mime}");
    }
    assert_eq!(sniff_font(&eot([3, 0, 2]), &l()), None);
    assert_eq!(sniff_font(b"wOF", &l()), None);
    assert_eq!(sniff_font(&png(), &l()), None);
}

#[test]
fn scriptable_rows() {
    let tags = [
        "<!DOCTYPE HTML",
        "<HTML",
        "<HEAD",
        "<SCRIPT",
        "<IFRAME",
        "<H1",
        "<DIV",
        "<FONT",
        "<TABLE",
        "<A",
        "<STYLE",
        "<TITLE",
        "<B",
        "<BODY",
        "<BR",
        "<P",
        "<!--",
    ];
    for t in tags {
        for case in [t.to_string(), t.to_ascii_lowercase()] {
            for end in [" ", ">"] {
                for lead in ["", " ", "\t\r\n\x0c  "] {
                    let doc = format!("{lead}{case}{end}x");
                    assert_eq!(unknown(doc.as_bytes()), "text/html", "{doc:?}");
                }
            }
            // No terminator: not the row.
            assert_ne!(
                unknown(format!("{case}x").as_bytes()),
                "text/html",
                "{case}"
            );
            assert_ne!(unknown(case.as_bytes()), "text/html", "{case}");
        }
    }
    // A line feed is white space before, and not a terminator.
    assert_ne!(unknown(b"<html\n>"), "text/html");
    assert_eq!(unknown(b"  <?xml version=\"1.0\"?>"), "text/xml");
    assert_ne!(unknown(b"<?XML"), "text/xml");
    assert_eq!(unknown(b"%PDF-1.4"), "application/pdf");
    assert_ne!(unknown(b" %PDF-1.4"), "application/pdf");
    assert_eq!(unknown(b"%!PS-Adobe-3.0"), "application/postscript");
    for bom in [&[0xfe, 0xff][..], &[0xff, 0xfe], &[0xef, 0xbb, 0xbf]] {
        let mut v = bom.to_vec();
        v.extend(b"<html>");
        assert_eq!(unknown(&v), "text/plain", "{bom:?}");
    }
}

#[test]
fn text_or_binary_every_byte() {
    for b in 0..=255u8 {
        let doc = [b'a', b, b'z'];
        let binary = matches!(b, 0x00..=0x08 | 0x0b | 0x0e..=0x1a | 0x1c..=0x1f);
        let want = if binary {
            "application/octet-stream"
        } else {
            "text/plain"
        };
        // Skip the bytes that begin a row of their own at the start; here they
        // are in the middle.
        assert_eq!(unknown(&doc), want, "{b:#x}");
    }
    assert_eq!(unknown(b""), "text/plain");
    assert_eq!(unknown(b"hello\nworld\r\n\ttab"), "text/plain");
    assert_eq!(unknown("héllo ✓".as_bytes()), "text/plain");
}

#[test]
fn supplied_types_and_the_rules() {
    // Unknown types, in the spellings the standard lists, and one that does not parse.
    for ct in [
        "unknown/unknown",
        "application/unknown",
        "*/*",
        "UNKNOWN/Unknown; x=y",
        "not a type",
        "",
    ] {
        assert_eq!(with(&png(), ct), "image/png", "{ct:?}");
        assert!(!is_supplied(&png(), ct, false), "{ct:?}");
    }
    assert_eq!(unknown(&png()), "image/png");
    // HTML and XML types stay whatever the bytes are.
    for ct in [
        "text/html",
        "text/html;charset=x",
        "text/xml",
        "application/xml",
        "application/atom+xml",
        "image/svg+xml",
    ] {
        assert!(is_supplied(&png(), ct, false), "{ct}");
        assert!(is_supplied(b"<html>", ct, false), "{ct}");
    }
    // Other types stay too.
    for ct in [
        "application/octet-stream",
        "application/json",
        "font/ttf",
        "text/css",
        "application/pdf",
    ] {
        assert!(is_supplied(&png(), ct, false), "{ct}");
    }
    // The Apache four are checked for text or binary, and only they.
    for ct in [
        "text/plain",
        "text/plain; charset=ISO-8859-1",
        "text/plain; charset=iso-8859-1",
        "text/plain; charset=UTF-8",
    ] {
        assert_eq!(with(&png(), ct), "application/octet-stream", "{ct}");
        assert_eq!(with(b"just text", ct), "text/plain", "{ct}");
        assert_eq!(with(b"<html><script>", ct), "text/plain", "{ct}");
        assert_eq!(with(b"\xef\xbb\xbf\x00", ct), "text/plain", "{ct}");
    }
    for ct in [
        "text/plain;charset=UTF-8",
        "TEXT/PLAIN",
        "text/plain; charset=utf-8",
        "text/plain; charset=gbk",
    ] {
        assert!(is_supplied(&png(), ct, false), "{ct}");
        assert!(is_supplied(b"<html>", ct, false), "{ct}");
    }
}

#[test]
fn nosniff() {
    for v in [
        "nosniff",
        "NoSniff",
        " nosniff ",
        "nosniff, other",
        "NOSNIFF,x",
        "\tnosniff\r\n",
    ] {
        assert!(parse_nosniff(v.as_bytes()), "{v:?}");
    }
    for v in [
        "",
        "no-sniff",
        "other, nosniff",
        "nosniffx",
        "sniff",
        "\"nosniff\"",
    ] {
        assert!(!parse_nosniff(v.as_bytes()), "{v:?}");
    }
    // A supplied type is what it is, whatever the bytes.
    assert!(is_supplied(&jpeg(), "image/png", true));
    assert!(is_supplied(&ogg(), "audio/mpeg", true));
    assert!(is_supplied(&png(), "text/plain", true));
    assert!(is_supplied(&png(), "text/plain; charset=UTF-8", true));
    assert!(is_supplied(b"<html>", "text/plain", true));
    // An unknown type: the patterns that can run script are skipped.
    assert_eq!(
        sniff(b"<html><body>", None, true, &l()).essence(),
        "text/plain"
    );
    assert_eq!(
        sniff(b"<?xml version=\"1.0\"?>", None, true, &l()).essence(),
        "text/plain"
    );
    assert_eq!(
        sniff(b"%PDF-1.4 \x00", None, true, &l()).essence(),
        "application/octet-stream"
    );
    // The rest are safe and still sniffed.
    assert_eq!(sniff(&png(), None, true, &l()).essence(), "image/png");
    assert_eq!(
        sniff(&flac(), Some(b"*/*"), true, &l()).essence(),
        "audio/flac"
    );
    assert_eq!(
        sniff(&zip(&[("a", b"b")]), None, true, &l()).essence(),
        "application/zip"
    );
    // And without it they are.
    assert_eq!(
        sniff(b"<html><body>", None, false, &l()).essence(),
        "text/html"
    );
}

#[test]
fn polyglots_go_the_standards_order() {
    // A GIF that goes on as HTML is a GIF.
    let mut gif_html = gif();
    gif_html.extend(b"<html><script>alert(1)</script>");
    assert_eq!(unknown(&gif_html), "image/gif");
    assert_eq!(with(&gif_html, "image/jpeg"), "image/gif");
    assert!(is_supplied(&gif_html, "text/plain;charset=gbk", false));
    // HTML that has a GIF header later is HTML.
    let mut html_gif = b"<html><body>".to_vec();
    html_gif.extend(gif());
    assert_eq!(unknown(&html_gif), "text/html");
    // A PDF with a zip tail, and a zip with a PDF in it.
    let mut pdf_zip = pdf();
    pdf_zip.extend(zip(&[("a.txt", b"hi")]));
    assert_eq!(unknown(&pdf_zip), "application/pdf");
    let mut zip_pdf = zip(&[("a.pdf", &pdf())]);
    zip_pdf.extend(pdf());
    assert_eq!(unknown(&zip_pdf), "application/zip");
    // A PNG, a JPEG and a WAV that carry HTML after their headers.
    for (head, want) in [
        (png(), "image/png"),
        (jpeg(), "image/jpeg"),
        (wav(), "audio/wave"),
        (ogg(), "application/ogg"),
    ] {
        let mut v = head;
        v.extend(b"<html><script>");
        assert_eq!(unknown(&v), want);
    }
    // A byte order mark first makes it text, though HTML follows.
    assert_eq!(unknown(b"\xef\xbb\xbf<html><script>"), "text/plain");
    // ID3 first is an MP3; XML first is XML even with a zip header after it.
    assert_eq!(unknown(b"ID3<html>"), "audio/mpeg");
    assert_eq!(unknown(b"<?xml ?>PK\x03\x04"), "text/xml");
    // A zip that is an ODT, with a PDF header as its first entry's data.
    let odt = zip(&[
        ("mimetype", b"application/vnd.oasis.opendocument.text"),
        ("x.pdf", &pdf()),
    ]);
    assert_eq!(unknown(&odt), "application/vnd.oasis.opendocument.text");
    // An EBML header that says matroska stays out of WebM even with a webm
    // string after it.
    let mut mkv = ebml("matroska");
    mkv.extend(b"webm");
    assert_ne!(unknown(&mkv), "video/webm");
}

#[test]
fn zip_refinements() {
    let odt = "application/vnd.oasis.opendocument.text";
    let ods = "application/vnd.oasis.opendocument.spreadsheet";
    let odp = "application/vnd.oasis.opendocument.presentation";
    let odg = "application/vnd.oasis.opendocument.graphics";
    for m in [odt, ods, odp, odg] {
        assert_eq!(unknown(&odf(m)), m);
        assert_eq!(refine_zip(&odf(m), &l()), Some(m));
    }
    assert_eq!(
        unknown(&ooxml("word")),
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
    );
    assert_eq!(
        unknown(&ooxml("xl")),
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
    );
    assert_eq!(
        unknown(&ooxml("ppt")),
        "application/vnd.openxmlformats-officedocument.presentationml.presentation"
    );
    // Not named: a plain zip, an unknown mimetype, `word/` before the
    // content types, no `word/` at all.
    assert_eq!(unknown(&zip(&[("a.txt", b"x")])), "application/zip");
    assert_eq!(unknown(&odf("application/epub+zip")), "application/zip");
    assert_eq!(
        unknown(&zip(&[
            ("word/document.xml", b"x"),
            ("[Content_Types].xml", b"x")
        ])),
        "application/zip"
    );
    assert_eq!(
        unknown(&zip(&[
            ("[Content_Types].xml", b"x"),
            ("other/a.xml", b"x")
        ])),
        "application/zip"
    );
    // An entry whose size is in a data descriptor stops the walk.
    let mut z = zip_entry_streamed("[Content_Types].xml", b"<Types/>");
    z.extend(zip_entry("word/document.xml", b"x"));
    assert_eq!(unknown(&z), "application/zip");
    // The ODF entry is not first: not its mimetype.
    let late = zip(&[
        ("a", b"b"),
        ("mimetype", b"application/vnd.oasis.opendocument.text"),
    ]);
    assert_eq!(unknown(&late), "application/zip");
    // The type was supplied: left alone, though `refine_zip` may be asked.
    let doc = odf(odt);
    assert!(is_supplied(&doc, "application/zip", false));
    assert_eq!(refine_zip(&doc, &l()), Some(odt));
    assert_eq!(refine_zip(b"not a zip", &l()), None);
    // The patterns look at 1445 bytes; the refinement at more.
    let mut big = zip(&[
        ("[Content_Types].xml", &vec![b'x'; 3000]),
        ("word/document.xml", b"x"),
    ]);
    assert_eq!(
        unknown(&big),
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
    );
    big.truncate(1000);
    assert_eq!(unknown(&big), "application/zip");
}

#[test]
fn one_sample_of_each_merged_format() {
    let docx = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
    let odt = "application/vnd.oasis.opendocument.text";
    let cases: Vec<(&str, Vec<u8>, &str, Option<Reader>)> = vec![
        ("png", png(), "image/png", Some(Reader::Media)),
        ("jpg", jpeg(), "image/jpeg", Some(Reader::Media)),
        ("gif", gif(), "image/gif", Some(Reader::Media)),
        ("webp", webp(), "image/webp", Some(Reader::Media)),
        ("bmp", bmp(), "image/bmp", Some(Reader::Bmp)),
        ("ico", ico(), "image/x-icon", Some(Reader::Bmp)),
        ("cur", cur(), "image/x-icon", Some(Reader::Bmp)),
        ("pdf", pdf(), "application/pdf", Some(Reader::Pdf)),
        ("flac", flac(), "audio/flac", Some(Reader::Audio)),
        ("ogg", ogg(), "application/ogg", Some(Reader::Audio)),
        ("webm", webm(), "video/webm", Some(Reader::Webm)),
        ("docx", ooxml("word"), docx, Some(Reader::Doc)),
        ("odt", odf(odt), odt, Some(Reader::Doc)),
        (
            "zip",
            zip(&[("a", b"b")]),
            "application/zip",
            Some(Reader::Zip),
        ),
        (
            "xlsx",
            ooxml("xl"),
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            Some(Reader::Zip),
        ),
        (
            "ods",
            odf("application/vnd.oasis.opendocument.spreadsheet"),
            "application/vnd.oasis.opendocument.spreadsheet",
            Some(Reader::Zip),
        ),
        ("mp4", mp4(), "video/mp4", None),
        ("mp3", mp3_id3(), "audio/mpeg", None),
        ("txt", b"hello".to_vec(), "text/plain", None),
    ];
    for (ext, bytes, mime, reader) in cases {
        let got = unknown(&bytes);
        assert_eq!(got, mime, "{ext}");
        assert_eq!(reader_for(&got), reader, "{ext}");
        let name = format!("file.{ext}");
        let check = check_extension(&name, &got);
        assert_eq!(check, ExtCheck::Agrees, "{ext}");
    }
    // Every sample is a valid verdict of the right kind.
    assert!(matches!(
        sniff(&png(), None, false, &l()),
        Verdict::Sniffed("image/png")
    ));
}

#[test]
fn extensions_that_disagree() {
    use ExtCheck::*;
    let cases: &[(&str, &str, ExtCheck)] = &[
        ("a.png", "image/png", Agrees),
        ("a.PNG", "image/png", Agrees),
        ("a.jpg", "image/jpeg", Agrees),
        ("a.jpeg", "image/jpeg", Agrees),
        (
            "a.png",
            "image/jpeg",
            Disagrees {
                expected: "image/png",
            },
        ),
        (
            "photo.jpg",
            "image/png",
            Disagrees {
                expected: "image/jpeg",
            },
        ),
        (
            "a.pdf",
            "text/plain",
            Disagrees {
                expected: "application/pdf",
            },
        ),
        (
            "a.pdf",
            "application/octet-stream",
            Disagrees {
                expected: "application/pdf",
            },
        ),
        (
            "a.txt",
            "image/png",
            Disagrees {
                expected: "text/plain",
            },
        ),
        ("a.txt", "text/plain", Agrees),
        (
            "a.html",
            "text/plain",
            Disagrees {
                expected: "text/html",
            },
        ),
        ("a.htm", "text/html", Agrees),
        (
            "a.xhtml",
            "text/plain",
            Disagrees {
                expected: "text/html",
            },
        ),
        ("a.xhtml", "text/xml", Agrees),
        ("a.xml", "text/xml", Agrees),
        ("a.xml", "application/xml", Agrees),
        (
            "a.xml",
            "text/plain",
            Disagrees {
                expected: "text/xml",
            },
        ),
        (
            "a.xml",
            "application/octet-stream",
            Disagrees {
                expected: "text/xml",
            },
        ),
        ("a.svg", "text/xml", Agrees),
        ("a.svg", "image/svg+xml", Agrees),
        (
            "a.svg",
            "text/plain",
            Disagrees {
                expected: "image/svg+xml",
            },
        ),
        (
            "a.svg",
            "text/html",
            Disagrees {
                expected: "image/svg+xml",
            },
        ),
        ("a.html", "text/html", Agrees),
        (
            "a.html",
            "image/gif",
            Disagrees {
                expected: "text/html",
            },
        ),
        ("a.docx", "application/zip", Agrees),
        (
            "a.docx",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            Agrees,
        ),
        (
            "a.docx",
            "application/vnd.oasis.opendocument.text",
            Disagrees {
                expected: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            },
        ),
        ("a.odt", "application/zip", Agrees),
        (
            "a.zip",
            "application/vnd.oasis.opendocument.text",
            Disagrees {
                expected: "application/zip",
            },
        ),
        ("a.ogg", "application/ogg", Agrees),
        ("a.mp4", "video/mp4", Agrees),
        ("a.tar.gz", "application/x-gzip", Agrees),
        ("a.ttf", "font/ttf", Agrees),
        ("a.ico", "image/x-icon", Agrees),
        ("a", "image/png", Unknown),
        (".", "image/png", Unknown),
        ("a.", "image/png", Unknown),
        ("a.xyz", "image/png", Unknown),
        ("a.verylongextension", "image/png", Unknown),
        ("a.p ng", "image/png", Unknown),
        ("dir.png/a", "image/png", Unknown),
        ("", "image/png", Unknown),
        (".png", "image/png", Agrees),
    ];
    for (name, essence, want) in cases {
        assert_eq!(check_extension(name, essence), *want, "{name} {essence}");
    }
}

#[test]
fn beyond_the_standard() {
    // Deliberate: under `nosniff` an unknown type skips PostScript with the
    // other script-bearing patterns (the standard's list is shorter).
    assert_eq!(
        sniff(b"%!PS-Adobe-3.0", None, true, &l()).essence(),
        "text/plain"
    );
    assert_eq!(unknown(b"%!PS-Adobe-3.0"), "application/postscript");
    // A lone MPEG audio frame is MP3 when the bytes stop before the next one.
    let two = mp3_frames();
    assert_eq!(unknown(&two[..420]), "audio/mpeg");
    assert_eq!(unknown(&two[..4]), "audio/mpeg");
    // FLAC.
    assert_eq!(unknown(&flac()), "audio/flac");
    // A byte order mark counts in a header of four bytes or more.
    for bom in [
        [0xfe, 0xff, 0, 0],
        [0xff, 0xfe, 0, 0],
        [0xef, 0xbb, 0xbf, 0],
    ] {
        assert_eq!(unknown(&bom), "text/plain", "{bom:?}");
        assert_eq!(
            unknown(&bom[..3]).contains("octet"),
            bom[0] != 0xef,
            "{bom:?}"
        );
    }
    assert_eq!(unknown(&[0xff, 0xfe]), "text/plain");
    assert_eq!(unknown(&[0xff, 0xfe, 0x00]), "application/octet-stream");
    assert_eq!(unknown(&[0xfe, 0xff, 0x00]), "application/octet-stream");
    // Fonts, in the unknown path, need a byte that text lacks: a text file
    // that begins `wOFF` or `OTTO` is text.
    for text in [
        &b"wOFF is a font format"[..],
        b"OTTO is a name",
        b"ttcf",
        b"wOF2 notes",
    ] {
        assert_eq!(unknown(text), "text/plain", "{text:?}");
    }
    assert_eq!(unknown(&woff()), "font/woff");
    assert_eq!(unknown(&otf()), "font/otf");
    // `sniff_font` alone takes the bytes as they are.
    assert_eq!(
        sniff_font(b"wOFF is a font format", &l()),
        Some("font/woff")
    );
}

#[test]
fn a_type_past_our_ceilings_is_not_a_way_to_script() {
    let html = b"<html><script>alert(1)</script>";
    let many: String = (0..65).map(|i| format!(";p{i}=v")).collect();
    let pad = " ".repeat(5000);
    let long_value = format!(";c={}", "v".repeat(5000));
    let before_pad = format!("{pad}text/plain");
    let cases = [
        format!("text/plain{many}"),
        format!("image/png{many}"),
        format!("text/plain; charset=gbk{many}"),
        format!("text/plain{pad}"),
        format!("image/png{pad}"),
        format!("text/plain{long_value}"),
        format!("image/png{long_value}"),
        format!("text/plain;{}", "x".repeat(5000)),
        before_pad,
        // An essence that is itself too long.
        format!("text/{}", "p".repeat(5000)),
        format!("{}/plain", "t".repeat(5000)),
    ];
    for ct in &cases {
        for nosniff in [false, true] {
            let v = sniff(html, Some(ct.as_bytes()), nosniff, &l());
            assert_ne!(
                v.essence(),
                "text/html",
                "{:?} {nosniff}",
                &ct[..ct.len().min(40)]
            );
            assert_ne!(v.essence(), "text/xml", "{:?}", &ct[..ct.len().min(40)]);
            let v = sniff(b"%PDF-1.7 \x00", Some(ct.as_bytes()), nosniff, &l());
            assert_ne!(v.essence(), "application/pdf");
        }
    }
    // Padded, the type is still the type, and the rules for it still apply.
    assert!(is_supplied(html, &cases[0], false));
    assert!(is_supplied(&png(), &cases[3], false));
    assert_eq!(with(&jpeg(), &cases[1]), "image/jpeg");
    // A value this long that does not parse at all (no type) is the
    // standard's unknown, as any garbage is.
    assert_eq!(with(html, "garbage"), "text/html");
}
