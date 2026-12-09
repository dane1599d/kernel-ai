//! Files that lie about themselves.

mod common;
use common::*;

fn flac_with(block: Vec<u8>) -> Vec<u8> {
    flac(&[streaminfo(), (6, block)])
}

fn refusals(file: &[u8]) -> Vec<Refusal> {
    let c = read_flac(file, &l()).unwrap();
    assert!(c.pictures.is_empty(), "{:?}", c.pictures);
    c.refused.iter().map(|r| r.why).collect()
}

/// Every range a picture holds lies in `file`.
fn inside(c: &Covers, file: &[u8]) {
    for p in &c.pictures {
        assert!(p.bytes(file).is_some_and(|b| !b.is_empty()), "{p:?}");
        assert!(
            [
                "image/png",
                "image/jpeg",
                "image/gif",
                "image/webp",
                "image/bmp"
            ]
            .contains(&p.mime)
        );
    }
}

#[test]
fn lengths_that_run_past_the_block_are_refused() {
    let img = png(40);
    let bad = [
        // The picture is longer than what is left, by one and by a lot.
        raw_block(
            3,
            9,
            b"image/png",
            0,
            b"",
            [0; 4],
            img.len() as u32 + 1,
            &img,
        ),
        raw_block(3, 9, b"image/png", 0, b"", [0; 4], u32::MAX, &img),
        raw_block(3, 9, b"image/png", 0, b"", [0; 4], 0x8000_0000, &img),
        // The MIME type's length overflows, or is just past.
        raw_block(3, u32::MAX, b"image/png", 0, b"", [0; 4], 40, &img),
        raw_block(3, 0xffff_fff9, b"image/png", 0, b"", [0; 4], 40, &img),
        raw_block(3, 1 << 31, b"image/png", 0, b"", [0; 4], 40, &img),
        // The description's.
        raw_block(3, 9, b"image/png", u32::MAX, b"", [0; 4], 40, &img),
        raw_block(3, 9, b"image/png", 0xffff_fffc, b"abcd", [0; 4], 40, &img),
    ];
    for b in bad {
        let r = refusals(&flac_with(b));
        assert!(r == [Refusal::Length] || r == [Refusal::TooBig], "{r:?}");
    }
    // A block cut short anywhere inside its fixed fields.
    let whole = pic(3, "image/png", &img).block();
    for n in 0..whole.len() {
        let c = read_flac(&flac_with(whole[..n].to_vec()), &l()).unwrap();
        assert!(c.pictures.is_empty() && c.refused.len() == 1, "{n}");
    }
    assert_eq!(
        read_flac(&flac_with(whole.clone()), &l())
            .unwrap()
            .pictures
            .len(),
        1
    );
}

#[test]
fn a_block_past_the_file_is_an_error_and_so_is_every_cut() {
    let file = flac(&[
        streaminfo(),
        (6, pic(3, "image/png", &png(60)).block()),
        (1, vec![0; 9]),
    ]);
    let end_of_blocks = file.len() - 8;
    for n in 0..end_of_blocks {
        let r = read_flac(&file[..n], &l());
        assert!(
            matches!(r, Err(Error::Truncated | Error::Unsupported)),
            "{n}: {r:?}"
        );
    }
    // A length of 16 MiB - 1 in a few bytes.
    let mut f = b"fLaC".to_vec();
    f.extend([0x86, 0xff, 0xff, 0xff, 1, 2, 3]);
    assert_eq!(read_flac(&f, &l()), Err(Error::Truncated));
    // No last-block flag and no more blocks.
    let mut f = flac(&[streaminfo()]);
    f[4] &= 0x7f;
    f.truncate(4 + 4 + 34);
    assert_eq!(read_flac(&f, &l()), Err(Error::Truncated));
    // Block type 127 is not one.
    assert_eq!(
        read_flac(&flac(&[(127, vec![])]), &l()),
        Err(Error::Malformed)
    );
}

#[test]
fn a_flac_of_endless_blocks_stops_at_the_ceiling() {
    let blocks: Vec<_> = (0..10_000).map(|_| (1u8, Vec::new())).collect();
    assert_eq!(
        read_flac(&flac(&blocks), &l()),
        Err(Error::TooBig(Ceiling::Blocks))
    );
    let few: Vec<_> = (0..4000).map(|_| (1u8, Vec::new())).collect();
    assert!(read_flac(&flac(&few), &l()).is_ok());
}

#[test]
fn what_is_not_an_image_is_refused_whatever_it_claims() {
    let things: [Vec<u8>; 8] = [
        html(),
        svg(),
        b"<?xml version=\"1.0\"?><svg/>".to_vec(),
        b"%PDF-1.7 not a picture".to_vec(),
        b"plain text".to_vec(),
        vec![],
        vec![0; 100],
        b"MZ\x90\0\x03\0\0\0 an executable".to_vec(),
    ];
    for t in &things {
        for claim in ["image/png", "image/jpeg", "text/html", "image/svg+xml", ""] {
            assert_eq!(
                refusals(&flac_with(pic(3, claim, t).block())),
                [Refusal::NotAnImage]
            );
        }
        let ogg = vorbis_file(&[mbp(&pic(3, "image/png", t).block())], 255);
        let c = read_ogg(&ogg, &l()).unwrap();
        assert!(c.pictures.is_empty());
        assert_eq!(
            c.refused,
            [Refused {
                index: 0,
                why: Refusal::NotAnImage
            }]
        );
    }
    // Types the standard sniffs that are not on the list.
    for icon in [
        b"\0\0\x01\0\x01\0 icon".to_vec(),
        b"RIFF\0\0\0\0WAVEfmt ".to_vec(),
        b"OggS\0\x02 audio".to_vec(),
    ] {
        assert_eq!(
            refusals(&flac_with(pic(3, "image/png", &icon).block())),
            [Refusal::NotAnImage]
        );
    }
    // An image is still one with a script after it: it is for a decoder.
    let mut tricky = png(10);
    tricky.extend(html());
    assert_eq!(
        read_flac(&flac_with(pic(3, "image/png", &tricky).block()), &l())
            .unwrap()
            .pictures
            .len(),
        1
    );
}

#[test]
fn the_link_form_is_refused_and_nothing_is_fetched() {
    let url = b"http://example.com/cover.png";
    for data in [&url[..], b"file:///etc/passwd", b""] {
        assert_eq!(
            refusals(&flac_with(pic(3, "-->", data).block())),
            [Refusal::Link]
        );
        let ogg = opus_file(&[mbp(&pic(3, "-->", data).block())], 255);
        assert_eq!(read_ogg(&ogg, &l()).unwrap().refused[0].why, Refusal::Link);
    }
    // It is only `-->`; a longer or different string is a MIME type that is wrong.
    for m in ["--->", "-- >", "->"] {
        assert_eq!(refusals(&flac_with(pic(3, m, url).block())).len(), 1);
    }
}

#[test]
fn mime_strings_are_printable_ascii_and_short() {
    for m in [
        &b"image/\0png"[..],
        b"image/png\n",
        b"image/\xffpng",
        "image/\u{202e}png".as_bytes(),
        b"image/\x7f",
    ] {
        let img = png(10);
        let p = Pic {
            mime: m,
            ..pic(3, "", &img)
        };
        assert_eq!(refusals(&flac_with(p.block())), [Refusal::Mime], "{m:?}");
    }
    let long = vec![b'a'; 1025];
    let img = png(10);
    let p = Pic {
        mime: &long,
        ..pic(3, "", &img)
    };
    assert_eq!(refusals(&flac_with(p.block())), [Refusal::Mime]);
    let ok = vec![b'a'; 1024];
    let p = Pic {
        mime: &ok,
        ..pic(3, "", &img)
    };
    assert_eq!(
        read_flac(&flac_with(p.block()), &l()).unwrap().pictures[0].claim,
        Claim::Disagrees
    );
}

#[test]
fn sizes_past_a_ceiling_are_refused_before_anything_is_made() {
    let tight = Limits {
        max_picture: 100,
        max_block: 400,
        ..l()
    };
    let file = flac(&[
        (6, pic(3, "image/png", &png(100)).block()),
        (6, pic(3, "image/png", &png(92)).block()),
        (6, pic(3, "image/png", &vec![0u8; 1000]).block()),
    ]);
    let c = read_flac(&file, &tight).unwrap();
    assert_eq!(c.pictures.len(), 1);
    assert_eq!(
        c.refused,
        [
            Refused {
                index: 0,
                why: Refusal::TooBig
            },
            Refused {
                index: 2,
                why: Refusal::TooBig
            }
        ]
    );
    // A picture block over `max_block` is skipped unread.
    let big = flac(&[(6, pic(3, "image/png", &png(1000)).block())]);
    assert_eq!(
        read_flac(&big, &tight).unwrap().refused[0].why,
        Refusal::TooBig
    );
}

#[test]
fn base64_that_is_wrong_is_refused() {
    let good = b64(&pic(3, "image/png", &png(50)).block());
    let comment = |v: &[u8]| {
        let c = [b"METADATA_BLOCK_PICTURE=".to_vec(), v.to_vec()].concat();
        read_ogg(&vorbis_file(&[c], 255), &l()).unwrap()
    };
    assert_eq!(comment(&good).pictures.len(), 1);
    let mut cases: Vec<Vec<u8>> = vec![
        good[..good.len() - 1].to_vec(),
        [&good[..], b"="].concat(),
        [&good[..], b"\n"].concat(),
        [b" ", &good[..]].concat(),
        good.iter()
            .map(|&b| {
                if b == b'+' {
                    b'-'
                } else if b == b'/' {
                    b'_'
                } else {
                    b
                }
            })
            .chain(*b"@@@@")
            .collect(),
        b"====".to_vec(),
        b"AAAA====".to_vec(),
        b"!!!!".to_vec(),
        b"A".to_vec(),
    ];
    // Padding in the middle, a character outside the alphabet in the middle.
    let mut mid = good.clone();
    mid[8] = b'=';
    cases.push(mid);
    let mut mid = good.clone();
    mid[8] = b'*';
    cases.push(mid);
    for bad in cases {
        let c = comment(&bad);
        assert!(c.pictures.is_empty(), "{}", String::from_utf8_lossy(&bad));
        assert!(
            matches!(c.refused[0].why, Refusal::Base64),
            "{}",
            String::from_utf8_lossy(&bad)
        );
    }
    // An empty comment value is a block that is cut short.
    assert_eq!(comment(b"").refused[0].why, Refusal::Length);
    // Stray bits in the last character.
    let one = b64(&[1, 2, 3, 4]);
    let mut stray = one.clone();
    stray[5] = b'B';
    assert_eq!(decode_base64(&one, 10).unwrap().len(), 4);
    assert_eq!(decode_base64(&stray, 10), None);
}

#[test]
fn base64_past_its_caps_is_refused_unread() {
    let img = png(3000);
    let block = pic(3, "image/png", &img).block();
    let tight = Limits {
        max_base64: 100,
        ..l()
    };
    let c = read_ogg(&vorbis_file(&[mbp(&block)], 255), &tight).unwrap();
    assert_eq!(c.refused[0].why, Refusal::TooBig);
    // Garbage as long as the cap is allowed, and is then wrong.
    let c = read_ogg(
        &vorbis_file(
            &[[b"METADATA_BLOCK_PICTURE=".to_vec(), vec![b'A'; 100]].concat()],
            255,
        ),
        &tight,
    )
    .unwrap();
    assert_eq!(c.refused[0].why, Refusal::NotAnImage);
    let c = read_ogg(
        &vorbis_file(
            &[[b"METADATA_BLOCK_PICTURE=".to_vec(), vec![b'A'; 104]].concat()],
            255,
        ),
        &tight,
    )
    .unwrap();
    assert_eq!(c.refused[0].why, Refusal::TooBig);
    // A picture is held to `max_picture`; a packet to `max_block`.
    let tight = Limits {
        max_picture: 4000,
        ..l()
    };
    let c = read_ogg(
        &vorbis_file(
            &[mbp(&block), mbp(&pic(3, "image/png", &png(6000)).block())],
            255,
        ),
        &tight,
    )
    .unwrap();
    assert_eq!((c.pictures.len(), c.refused[0].index), (1, 1));
    assert_eq!(c.refused[0].why, Refusal::TooBig);
}

#[test]
fn a_comment_block_with_lies_in_it_is_an_error() {
    let ok = vorbis_comments(&[b"A=b".to_vec()]);
    let file = |p: &[u8]| ogg(1, &[vorbis_id(), p.to_vec(), setup()], 255);
    assert!(read_ogg(&file(&ok), &l()).is_ok());
    // The vendor string's length.
    let mut p = ok.clone();
    p[7..11].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(read_ogg(&file(&p), &l()), Err(Error::Truncated));
    // The count is a lot more than there is, or the length of a comment is.
    let mut p = ok.clone();
    p[17..21].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(read_ogg(&file(&p), &l()), Err(Error::Truncated));
    let mut p = ok.clone();
    p[17 + 4..17 + 8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(read_ogg(&file(&p), &l()), Err(Error::Truncated));
    // Cut anywhere in the packet's fields.
    for n in 7..ok.len() - 1 {
        assert_eq!(
            read_ogg(&file(&ok[..n]), &l()),
            Err(Error::Truncated),
            "{n}"
        );
    }
    // Not the comment header.
    let wrong = ogg(1, &[vorbis_id(), setup(), setup()], 255);
    assert_eq!(read_ogg(&wrong, &l()), Err(Error::Malformed));
    let wrong = ogg(1, &[opus_id(), vorbis_comments(&[])], 255);
    assert_eq!(read_ogg(&wrong, &l()), Err(Error::Malformed));
    // Only so many comments are walked.
    let many: Vec<Vec<u8>> = (0..5000).map(|_| b"A=b".to_vec()).collect();
    let lim = Limits {
        max_comments: 10,
        ..l()
    };
    let late = [
        many.clone(),
        vec![mbp(&pic(3, "image/png", &png(9)).block())],
    ]
    .concat();
    // What is past it is counted, not hidden.
    let c = read_ogg(&vorbis_file(&late, 255), &lim).unwrap();
    assert!(c.pictures.is_empty() && c.refused.is_empty());
    assert_eq!(c.skipped, 5001 - 10);
    let lim = Limits {
        max_pages: 5000,
        ..l()
    };
    let c = read_ogg(&vorbis_file(&late, 255), &lim).unwrap();
    assert_eq!((c.pictures.len(), c.skipped), (0, 5001 - 4096));
    // A comment block over `max_block` in a FLAC is counted too.
    let block = vorbis_comments(&[mbp(&pic(3, "image/png", &png(900)).block())])[7..].to_vec();
    let file = flac(&[streaminfo(), (4, block.clone())]);
    let c = read_flac(&file, &l()).unwrap();
    assert_eq!((c.pictures.len(), c.skipped), (1, 0));
    let tight = Limits {
        max_block: block.len() - 1,
        ..l()
    };
    let c = read_flac(&file, &tight).unwrap();
    assert_eq!((c.pictures.len(), c.skipped), (0, 1));
}

#[test]
fn a_skeleton_or_other_stream_may_come_before_the_audio() {
    let img = png(300);
    let audio = vorbis_file(&[mbp(&pic(3, "image/png", &img).block())], 255);
    let skel = page(2, 50, 0, &[16], b"fishead\0abcdefgh");
    let eos = page(4, 50, 1, &[3], b"abc");
    for file in [
        [skel.clone(), audio.clone(), eos.clone()].concat(),
        [
            skel.clone(),
            page(2, 60, 0, &[8], b"\x80theora?"),
            audio.clone(),
        ]
        .concat(),
    ] {
        let c = read_ogg(&file, &l()).unwrap();
        assert_eq!(c.pictures.len(), 1);
        assert_eq!(c.pictures[0].data, Data::Bytes(img.clone()));
    }
    let opus = opus_file(&[mbp(&pic(3, "image/png", &img).block())], 255);
    assert_eq!(
        read_ogg(&[skel.clone(), opus].concat(), &l())
            .unwrap()
            .pictures
            .len(),
        1
    );
    // Only streams of other codecs: nothing to read, said so.
    assert_eq!(read_ogg(&skel, &l()), Err(Error::Unsupported));
    assert_eq!(
        read_ogg(&[skel.clone(), page(0, 50, 1, &[1], b"x")].concat(), &l()),
        Err(Error::Unsupported)
    );
}

#[test]
fn ogg_pages_with_a_wrong_crc_or_header_are_refused() {
    let img = png(3000);
    let file = vorbis_file(&[mbp(&pic(3, "image/png", &img).block())], 3);
    assert!(read_ogg(&file, &l()).is_ok());
    let starts = page_starts(&file);
    // The pages the reader walks: up to where the cut file first reads.
    let walked = (1..=starts.len())
        .map(|k| starts.get(k).copied().unwrap_or(file.len()))
        .find(|&end| read_ogg(&file[..end], &l()).is_ok())
        .unwrap();
    assert!(walked > starts[2]);
    // A flip of any one byte of those pages gives an error, never a picture
    // and never a panic.
    for i in 0..walked {
        let mut f = file.clone();
        f[i] ^= 0x01;
        assert!(read_ogg(&f, &l()).is_err(), "byte {i}");
    }
    // The error is the CRC when the rest is well formed.
    let mut f = file.clone();
    f[starts[1] + 40] ^= 0x80;
    assert_eq!(read_ogg(&f, &l()), Err(Error::Crc));
    // A header that was changed with its CRC made right is still caught.
    for (i, v, e) in [(0usize, b'X', Error::Page), (4, 1, Error::Page)] {
        let mut f = file.clone();
        f[i] = v;
        fix_crc(&mut f);
        assert_eq!(read_ogg(&f, &l()), Err(e));
    }
}

#[test]
fn ogg_pages_missing_repeated_or_out_of_order_are_refused() {
    let comments = [mbp(&pic(3, "image/png", &png(6000)).block())];
    let file = vorbis_file(&comments, 3);
    let starts = page_starts(&file);
    assert!(starts.len() > 8);
    let page_of =
        |i: usize| file[starts[i]..starts.get(i + 1).copied().unwrap_or(file.len())].to_vec();
    let join = |order: &[usize]| order.iter().flat_map(|&i| page_of(i)).collect::<Vec<u8>>();
    let n = starts.len();
    let all: Vec<usize> = (0..n).collect();
    assert!(
        read_ogg(
            &join(&all),
            &Limits {
                max_pages: 100,
                ..l()
            }
        )
        .is_ok()
    );
    let lim = Limits {
        max_pages: 100,
        ..l()
    };
    // A missing page, in the first page, in the middle.
    for gone in [0usize, 1, 3, 4] {
        let order: Vec<usize> = all.iter().copied().filter(|&i| i != gone).collect();
        assert_eq!(
            read_ogg(&join(&order), &lim),
            Err(Error::Sequence),
            "page {gone}"
        );
    }
    // A repeat, a swap.
    assert_eq!(
        read_ogg(&join(&[0, 1, 2, 2, 3, 4]), &lim),
        Err(Error::Sequence)
    );
    assert_eq!(
        read_ogg(&join(&[0, 2, 1, 3, 4]), &lim),
        Err(Error::Sequence)
    );
    // A first page that is not the start of a stream.
    let mut f = file.clone();
    f[5] &= !2;
    fix_crc(&mut f);
    assert_eq!(read_ogg(&f, &lim), Err(Error::Sequence));
    // A continuation flag where nothing continues, and none where it does.
    let mut f = file.clone();
    f[5] |= 1;
    fix_crc(&mut f);
    assert_eq!(read_ogg(&f, &lim), Err(Error::Sequence));
    let mut f = file.clone();
    f[starts[3] + 5] &= !1;
    fix_crc(&mut f[starts[3]..]);
    assert_eq!(read_ogg(&f, &lim), Err(Error::Sequence));
    // Streams of other serials in between are skipped.
    let other = ogg(99, &[b"\x01other".to_vec()], 255);
    let mixed = [
        page_of(0),
        other.clone(),
        join(&all[1..2]),
        other.clone(),
        join(&all[2..]),
    ]
    .concat();
    assert_eq!(read_ogg(&mixed, &lim).unwrap().pictures.len(), 1);
    // A file that ends before the comment packet does.
    assert_eq!(read_ogg(&join(&[0, 1, 2]), &lim), Err(Error::Truncated));
    assert_eq!(read_ogg(b"", &lim), Err(Error::Truncated));
}

#[test]
fn a_packet_over_too_many_pages_or_too_many_bytes_is_refused() {
    let big = [vec![b'A'; 100_000]];
    let file = vorbis_file(&[[b"X=".to_vec(), big[0].clone()].concat()], 1);
    // One segment a page: 400 pages.
    assert_eq!(
        read_ogg(
            &file,
            &Limits {
                max_pages: 100,
                ..l()
            }
        ),
        Err(Error::TooBig(Ceiling::Pages))
    );
    assert!(
        read_ogg(
            &file,
            &Limits {
                max_pages: 1000,
                ..l()
            }
        )
        .is_ok()
    );
    assert_eq!(read_ogg(&file, &l()), Ok(Covers::default()));
    let file = vorbis_file(&[[b"X=".to_vec(), big[0].clone()].concat()], 255);
    assert_eq!(
        read_ogg(
            &file,
            &Limits {
                max_block: 50_000,
                ..l()
            }
        ),
        Err(Error::TooBig(Ceiling::Block))
    );
    assert!(
        read_ogg(
            &file,
            &Limits {
                max_block: 100_100,
                ..l()
            }
        )
        .is_ok()
    );
    // Pages of other streams count against the ceiling too.
    let other: Vec<u8> = (0..300).flat_map(|i| page(0, 5, i, &[1], b"x")).collect();
    let mut f = vorbis_file(&[b"X=y".to_vec()], 1);
    let first = page_len(&f);
    f.splice(first..first, other);
    assert_eq!(
        read_ogg(
            &f,
            &Limits {
                max_pages: 100,
                ..l()
            }
        ),
        Err(Error::TooBig(Ceiling::Pages))
    );
}

#[test]
fn a_thumbnail_outside_the_file_or_not_an_image_gives_no_picture() {
    // Offset and length that lie outside the block, in all the ways.
    for (at, len) in [
        (56u32, 5000u32),
        (5000, 10),
        (u32::MAX, 10),
        (56, u32::MAX),
        (u32::MAX - 3, 8),
        (0, 0),
        (56, 0),
    ] {
        let file = jpeg_with(&tiff(at, len, &jpeg(40)));
        let c = read_exif(&file, &l()).unwrap();
        assert!(c.pictures.is_empty(), "{at} {len}");
        inside(&c, &file);
    }
    // One that is in the block but is not an image, however it is named.
    for t in [html(), svg(), b"just text".to_vec(), vec![0; 20]] {
        let file = photo(&t);
        let c = read_exif(&file, &l()).unwrap();
        assert!(c.pictures.is_empty());
        assert_eq!(
            c.refused,
            [Refused {
                index: 0,
                why: Refusal::NotAnImage
            }],
            "{t:?}"
        );
    }
    // None are looked at when no picture is allowed.
    let c = read_exif(
        &photo(&jpeg(50)),
        &Limits {
            max_pictures: 0,
            ..l()
        },
    )
    .unwrap();
    assert_eq!((c.pictures.len(), c.dropped), (0, 1));
    // One over the ceiling.
    let file = photo(&jpeg(500));
    let c = read_exif(
        &file,
        &Limits {
            max_picture: 100,
            ..l()
        },
    )
    .unwrap();
    assert_eq!(c.refused[0].why, Refusal::TooBig);
    // Not a file with Exif.
    assert_eq!(
        read_exif(b"hello", &l()),
        Err(Error::Exif(kaiexif::Error::Unknown))
    );
    // Every cut of a good file gives an error or no pictures that stray.
    let file = photo(&jpeg(200));
    for n in 0..file.len() {
        let c = read_exif(&file[..n], &l());
        if let Ok(c) = c {
            inside(&c, &file[..n]);
        }
    }
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

#[test]
fn random_damage_never_panics_and_no_range_strays() {
    let img = png(300);
    let mut p = pic(3, "image/png", &img);
    p.desc = b"desc";
    let files = [
        flac(&[
            streaminfo(),
            (6, p.block()),
            (6, pic(4, "image/jpeg", &jpeg(100)).block()),
        ]),
        vorbis_file(&[mbp(&p.block()), b"A=b".to_vec()], 2),
        opus_file(&[mbp(&p.block())], 255),
        photo(&jpeg(150)),
    ];
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for file in &files {
        let lim = Limits {
            max_pages: 300,
            ..l()
        };
        for round in 0..3000 {
            let mut f = file.clone();
            for _ in 0..1 + rng.next() % 4 {
                let i = (rng.next() % f.len() as u64) as usize;
                f[i] = rng.next() as u8;
            }
            // Half the time on an Ogg, make the CRCs right so the damage is read.
            if round % 2 == 0 && f.starts_with(b"OggS") {
                let mut at = 0;
                while at + 27 <= f.len() && f[at..].starts_with(b"OggS") {
                    let n = page_len(&f[at..]);
                    if at + n > f.len() {
                        break;
                    }
                    fix_crc(&mut f[at..]);
                    at += n;
                }
            }
            if round % 7 == 0 {
                f.truncate((rng.next() % f.len() as u64) as usize);
            }
            if let Ok(c) = read(&f, &lim) {
                inside(&c, &f);
                assert!(c.pictures.len() + c.refused.len() <= lim.max_pictures);
            }
        }
    }
}

#[test]
fn a_padded_claim_is_text_and_never_read_as_a_content_type() {
    // kaicover reads the claim as printable ASCII of at most `max_text` and
    // sniffs the bytes with no Content-Type, so a padded claim is never parsed
    // as a type: the picture is found by its bytes, the claim is kept as
    // written, and it only counts as disagreeing with the type found.
    let img = png(10);
    let claim = format!("image/png{}x", " ".repeat(900));
    let p = pic(3, &claim, &img);
    let c = read_flac(&flac_with(p.block()), &l()).unwrap();
    assert_eq!(c.pictures.len(), 1);
    assert_eq!(c.pictures[0].mime, "image/png");
    assert_eq!(c.pictures[0].claimed, claim);
    assert_eq!(c.pictures[0].claim, Claim::Disagrees);
}
