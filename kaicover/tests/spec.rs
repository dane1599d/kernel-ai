//! What is read, and how it is reported.

mod common;
use common::*;

#[test]
fn a_flac_gives_its_pictures_as_ranges_of_the_file() {
    let (front, back) = (png(300), jpeg(200));
    let mut p = pic(3, "image/png", &front);
    p.desc = b"Front";
    p.dims = [600, 600, 24, 0];
    let file = flac(&[
        streaminfo(),
        (6, p.block()),
        (1, vec![0; 50]),
        (6, pic(4, "image/jpeg", &back).block()),
    ]);
    let c = read_flac(&file, &l()).unwrap();
    assert!(c.refused.is_empty() && c.dropped == 0);
    assert_eq!(c.pictures.len(), 2);
    let a = &c.pictures[0];
    assert_eq!(
        (a.source, a.kind, a.mime),
        (Source::Flac, Kind::FrontCover, "image/png")
    );
    assert_eq!((a.claimed.as_str(), a.claim), ("image/png", Claim::Agrees));
    assert_eq!(a.description, "Front");
    assert_eq!((a.width, a.height, a.depth, a.colors), (600, 600, 24, 0));
    assert!(matches!(a.data, Data::Range(_)));
    assert_eq!(a.bytes(&file).unwrap(), &front[..]);
    assert_eq!(a.len(), front.len());
    assert_eq!(c.pictures[1].kind, Kind::BackCover);
    assert_eq!(c.pictures[1].bytes(&file).unwrap(), &back[..]);
    // A range is not another file's.
    assert_eq!(a.bytes(&file[..10]), None);
}

#[test]
fn every_image_type_is_kept_and_named_by_its_bytes() {
    let imgs = [
        (png(40), "image/png"),
        (jpeg(40), "image/jpeg"),
        (gif(40), "image/gif"),
        (webp(40), "image/webp"),
        (bmp(40), "image/bmp"),
    ];
    for (bytes, mime) in imgs {
        let file = flac(&[streaminfo(), (6, pic(3, mime, &bytes).block())]);
        let c = read_flac(&file, &l()).unwrap();
        assert_eq!(c.pictures[0].mime, mime);
        assert_eq!(c.pictures[0].claim, Claim::Agrees);
    }
}

#[test]
fn a_claim_that_is_not_the_bytes_is_reported() {
    let cases = [
        ("image/png", "image/jpeg", Claim::Disagrees),
        ("image/jpg", "image/jpeg", Claim::Agrees),
        ("IMAGE/JPEG", "image/jpeg", Claim::Agrees),
        ("image/jpeg; q=1", "image/jpeg", Claim::Agrees),
        ("", "image/jpeg", Claim::Unclaimed),
        ("text/html", "image/jpeg", Claim::Disagrees),
    ];
    for (claimed, mime, want) in cases {
        let file = flac(&[(6, pic(3, claimed, &jpeg(30)).block())]);
        let c = read_flac(&file, &l()).unwrap();
        assert_eq!(
            (c.pictures[0].mime, c.pictures[0].claim),
            (mime, want),
            "{claimed}"
        );
        assert_eq!(c.pictures[0].claimed, claimed);
    }
}

#[test]
fn types_are_the_apic_table() {
    let names = [
        Kind::Other,
        Kind::FileIcon32,
        Kind::OtherFileIcon,
        Kind::FrontCover,
        Kind::BackCover,
        Kind::Leaflet,
        Kind::Media,
        Kind::LeadArtist,
        Kind::Artist,
        Kind::Conductor,
        Kind::Band,
        Kind::Composer,
        Kind::Lyricist,
        Kind::RecordingLocation,
        Kind::DuringRecording,
        Kind::DuringPerformance,
        Kind::ScreenCapture,
        Kind::BrightFish,
        Kind::Illustration,
        Kind::BandLogo,
        Kind::PublisherLogo,
    ];
    let mut blocks = vec![streaminfo()];
    for n in 0..=22 {
        blocks.push((6, pic(n, "image/png", &png(10)).block()));
    }
    blocks.push((6, pic(u32::MAX, "image/png", &png(10)).block()));
    let c = read_flac(&flac(&blocks), &l()).unwrap();
    for (i, k) in names.iter().enumerate() {
        assert_eq!(c.pictures[i].kind, *k);
    }
    assert_eq!(c.pictures[21].kind, Kind::Unknown(21));
    assert_eq!(c.pictures[23].kind, Kind::Unknown(u32::MAX));
}

#[test]
fn descriptions_lose_what_cannot_be_seen_or_would_turn_the_text() {
    let cases: [(&[u8], &str); 7] = [
        ("track\u{202e}fdp.exe".as_bytes(), "trackfdp.exe"),
        (b"a\0b\x1b[31mc\x07d\r\ne", "ab[31mcde"),
        (
            "a\u{200b}b\u{feff}c\u{2066}d\u{ad}e\u{3164}f".as_bytes(),
            "abcdef",
        ),
        ("  caf\u{e9} \u{1f3b5}  ".as_bytes(), "caf\u{e9} \u{1f3b5}"),
        (b"bad \xff\xfe bytes", "bad \u{fffd}\u{fffd} bytes"),
        (b"\x00\x01\x02", ""),
        ("\u{e0041}tag".as_bytes(), "tag"),
    ];
    for (raw, want) in cases {
        assert_eq!(clean_text(raw, 1024), want);
        let img = png(10);
        let mut p = pic(3, "image/png", &img);
        p.desc = raw;
        let c = read_flac(&flac(&[(6, p.block())]), &l()).unwrap();
        assert_eq!(c.pictures[0].description, want);
    }
    // Selectors and format controls of the scripts that have them.
    for c in [
        '\u{180b}',
        '\u{180c}',
        '\u{180d}',
        '\u{180f}',
        '\u{fe00}',
        '\u{fe0f}',
        '\u{13430}',
        '\u{1343f}',
        '\u{e0100}',
        '\u{e01ef}',
        // textsafe's list adds the unassigned ignorables.
        '\u{fff0}',
        '\u{fff8}',
        '\u{e0000}',
        '\u{e0fff}',
    ] {
        assert_eq!(clean_text(format!("a{c}b").as_bytes(), 1024), "ab", "{c:?}");
    }
    // U+E01F0 is past the selectors but in the plane's ignorable block
    // (textsafe), so it goes too; U+E1000 is past it and stays.
    assert_eq!(
        clean_text("a\u{1343f}\u{1fe}b\u{e01f0}\u{e1000}".as_bytes(), 1024),
        "a\u{1fe}b\u{e1000}"
    );
    // At most `max` bytes, on a character boundary, of what is kept.
    assert_eq!(
        clean_text("\u{202e}\u{202e}ab\u{e9}\u{e9}".as_bytes(), 4),
        "ab\u{e9}"
    );
    assert_eq!(clean_text("aaaa".as_bytes(), 0), "");
}

#[test]
fn base64_is_canonical_only() {
    for (plain, enc) in [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ] {
        assert_eq!(
            decode_base64(enc.as_bytes(), 100).unwrap(),
            plain.as_bytes()
        );
        assert_eq!(b64(plain.as_bytes()), enc.as_bytes());
    }
    let all: Vec<u8> = (0..=255).collect();
    assert_eq!(decode_base64(&b64(&all), 256).unwrap(), all);
    assert_eq!(decode_base64(&b64(&all), 255), None);
    for bad in [
        "Zg",
        "Zg=",
        "Z===",
        "====",
        "Zm9v=",
        "Zh==",
        "Zm9=",
        "Zm 9v",
        "Zm9v\n",
        "Zm-_",
        "Z\u{e9}9v",
        "=Zg=",
    ] {
        assert_eq!(decode_base64(bad.as_bytes(), 100), None, "{bad:?}");
    }
}

#[test]
fn vorbis_and_opus_give_pictures_from_their_comments() {
    let (a, b) = (png(500), jpeg(70_000));
    let mut p = pic(3, "image/png", &a);
    p.desc = "Cover \u{202e}art".as_bytes();
    let comments = vec![
        b"TITLE=Song".to_vec(),
        mbp(&p.block()),
        b"ARTIST=Someone".to_vec(),
        // The key is any case, and the picture may come after other text.
        [
            b"metadata_block_picture=".to_vec(),
            b64(&pic(4, "image/jpeg", &b).block()),
        ]
        .concat(),
    ];
    for (file, source) in [
        (vorbis_file(&comments, 255), Source::OggVorbis),
        (opus_file(&comments, 255), Source::OggOpus),
        // Pages of one segment: the comment packet runs over hundreds.
        (opus_file(&comments, 1), Source::OggOpus),
        (vorbis_file(&comments, 7), Source::OggVorbis),
    ] {
        let mut lim = l();
        lim.max_pages = 100_000;
        let c = read_ogg(&file, &lim).unwrap();
        assert_eq!(c.pictures.len(), 2);
        assert_eq!(
            (c.pictures[0].source, c.pictures[0].kind),
            (source, Kind::FrontCover)
        );
        assert_eq!(c.pictures[0].description, "Cover art");
        assert_eq!(c.pictures[0].data, Data::Bytes(a.clone()));
        assert_eq!(c.pictures[1].kind, Kind::BackCover);
        assert_eq!(c.pictures[1].bytes(&[]).unwrap(), &b[..]);
        assert!(c.refused.is_empty());
        assert_eq!(read(&file, &lim).unwrap(), c);
    }
}

#[test]
fn a_stream_with_no_pictures_gives_none() {
    let c = read_ogg(&vorbis_file(&[b"TITLE=x".to_vec()], 255), &l()).unwrap();
    assert_eq!(c, Covers::default());
    assert_eq!(c.best(), None);
    let c = read_flac(&flac(&[streaminfo()]), &l()).unwrap();
    assert_eq!(c, Covers::default());
}

#[test]
fn a_flacs_comment_block_may_carry_a_picture() {
    let p = png(80);
    let file = flac(&[
        streaminfo(),
        (
            4,
            vorbis_comments(&[mbp(&pic(3, "image/png", &p).block())])[7..].to_vec(),
        ),
        (6, pic(5, "image/png", &png(20)).block()),
    ]);
    let c = read_flac(&file, &l()).unwrap();
    assert_eq!(c.pictures.len(), 2);
    assert_eq!(c.pictures[0].data, Data::Bytes(p));
    assert_eq!(c.pictures[1].kind, Kind::Leaflet);
}

#[test]
fn the_exif_thumbnail_is_a_range_of_the_file() {
    let t = jpeg(300);
    let file = photo(&t);
    let c = read_exif(&file, &l()).unwrap();
    let p = &c.pictures[0];
    assert_eq!(
        (p.source, p.kind, p.mime, p.claim),
        (
            Source::Exif,
            Kind::Thumbnail,
            "image/jpeg",
            Claim::Unclaimed
        )
    );
    assert_eq!(p.bytes(&file).unwrap(), &t[..]);
    assert_eq!(read(&file, &l()).unwrap(), c);
    // No thumbnail, no pictures.
    let none = jpeg_with(&tiff(0, 0, b""));
    assert_eq!(read_exif(&none, &l()).unwrap(), Covers::default());
    assert_eq!(
        read_exif(&[0xff, 0xd8, 0xff, 0xd9], &l()).unwrap(),
        Covers::default()
    );
}

#[test]
fn the_best_picture_is_the_front_cover() {
    let thumb = photo(&jpeg(50));
    let t = read_exif(&thumb, &l()).unwrap();
    assert_eq!(t.best().unwrap().kind, Kind::Thumbnail);
    let file = flac(&[
        (6, pic(4, "image/png", &png(10)).block()),
        (6, pic(3, "image/png", &png(20)).block()),
    ]);
    assert_eq!(
        read_flac(&file, &l()).unwrap().best().unwrap().kind,
        Kind::FrontCover
    );
    let file = flac(&[
        (6, pic(5, "image/png", &png(10)).block()),
        (6, pic(4, "image/png", &png(20)).block()),
    ]);
    assert_eq!(
        read_flac(&file, &l()).unwrap().best().unwrap().kind,
        Kind::Leaflet
    );
}

#[test]
fn read_picks_by_sniffing_and_refuses_the_rest() {
    for f in [
        b"just text".to_vec(),
        b"PK\x03\x04zip".to_vec(),
        vec![],
        png(100),
        b"ID3\x04\0\0\0\0\0\0".to_vec(),
    ] {
        let r = read(&f, &l());
        assert!(
            matches!(r, Err(Error::Unsupported | Error::Exif(_))) || r == Ok(Covers::default()),
            "{r:?}"
        );
    }
    // Ogg of another codec.
    let speex = ogg(1, &[b"Speex   ".to_vec(), b"x".to_vec()], 255);
    assert_eq!(read_ogg(&speex, &l()), Err(Error::Unsupported));
    let tiny = Limits {
        max_input: 10,
        ..l()
    };
    assert_eq!(
        read(&flac(&[streaminfo()]), &tiny),
        Err(Error::TooBig(Ceiling::Input))
    );
    assert_eq!(Error::Crc.to_string(), "an Ogg page's CRC is wrong");
}

#[test]
fn pictures_past_the_ceiling_are_counted_not_read() {
    let mut blocks = vec![streaminfo()];
    for i in 0..10 {
        blocks.push((6, pic(0, "image/png", &png(10 + i)).block()));
    }
    let lim = Limits {
        max_pictures: 4,
        ..l()
    };
    let c = read_flac(&flac(&blocks), &lim).unwrap();
    assert_eq!((c.pictures.len(), c.dropped), (4, 6));
    let comments: Vec<_> = (0..10)
        .map(|_| mbp(&pic(0, "image/png", &png(10)).block()))
        .collect();
    let c = read_ogg(&vorbis_file(&comments, 255), &lim).unwrap();
    assert_eq!((c.pictures.len(), c.dropped), (4, 6));
}

#[test]
fn a_big_photo_is_read_whole_by_default() {
    let mut file = photo(&jpeg(300));
    file.extend(vec![0u8; 70 << 20]);
    assert_eq!(l().exif.max_input, l().max_input);
    let c = read_exif(&file, &l()).unwrap();
    assert_eq!(c.pictures.len(), 1);
    assert_eq!(read(&file, &l()).unwrap(), c);
    // The caller's own ceiling still holds.
    let small = Limits {
        max_input: 1 << 20,
        ..l()
    };
    assert_eq!(read_exif(&file, &small), Err(Error::TooBig(Ceiling::Input)));
}
