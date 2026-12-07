//! Profiles that lie: each is a named error, never a panic, a wild read or a
//! NaN in the output.

mod common;
use common::*;
use kaiicc::{Ceiling, Error, Limits, MatrixFault, Profile, Unsupported};

fn run(p: &[u8], l: &Limits) -> Result<kaiicc::Transform, Error> {
    Profile::parse(p, l)?.to_srgb()
}

fn err(p: &[u8]) -> Error {
    run(p, &limits()).unwrap_err()
}

/// The sRGB-like profile with one tag's data replaced.
fn with(tag: [u8; 4], data: Vec<u8>) -> Vec<u8> {
    let mut tags = rgb_tags(&SRGB, &srgb_trc());
    for t in &mut tags {
        if t.0 == tag {
            t.1 = data.clone();
        }
    }
    build(&Hdr::default(), &tags)
}

fn put32(p: &mut [u8], at: usize, v: u32) {
    p[at..at + 4].copy_from_slice(&v.to_be_bytes());
}

#[test]
fn the_good_one_is_good() {
    run(&srgb_like(), &limits()).unwrap();
}

#[test]
fn not_a_profile() {
    assert_eq!(err(b""), Error::Truncated);
    assert_eq!(err(&[0; 131]), Error::Truncated);
    assert_eq!(err(&srgb_like()[..131]), Error::Truncated);
    assert_eq!(err(&[0; 200]), Error::NotIcc);
    let mut p = srgb_like();
    p[39] = b'q';
    assert_eq!(err(&p), Error::NotIcc);
    let mut p = srgb_like();
    p[36..40].copy_from_slice(b"ACSP");
    assert_eq!(err(&p), Error::NotIcc);
}

#[test]
fn a_size_that_is_not_the_buffer() {
    let good = srgb_like();
    let n = good.len() as u32;
    // Above the buffer.
    for size in [n + 1, n + 4096, u32::MAX] {
        let mut p = good.clone();
        put32(&mut p, 0, size);
        assert_eq!(err(&p), Error::Truncated, "{size}");
    }
    // Under the header and the tag count.
    for size in [0, 1, 128, 131] {
        let mut p = good.clone();
        put32(&mut p, 0, size);
        assert_eq!(err(&p), Error::Size, "{size}");
    }
    // Below the buffer: the profile is what it says, and a tag that reaches
    // past that is out of range though the buffer holds it.
    let mut p = good.clone();
    put32(&mut p, 0, n - 4);
    assert!(matches!(err(&p), Error::TagRange(_)));
    // Cut at the table: the tags are all outside.
    let mut p = good.clone();
    put32(&mut p, 0, table_end(8) as u32 - 1);
    assert_eq!(err(&p), Error::Truncated);
    // Bytes after the size are not read.
    let mut p = good.clone();
    p.extend([0xff; 100]);
    run(&p, &limits()).unwrap();
}

#[test]
fn versions_classes_and_pcs() {
    for major in [0u8, 1, 3, 5, 255] {
        let mut p = srgb_like();
        p[8] = major;
        assert_eq!(err(&p), Error::Version(major));
    }
    let mut p = srgb_like();
    p[12..16].copy_from_slice(b"xxxx");
    assert_eq!(err(&p), Error::Header);
    let mut p = srgb_like();
    p[20..24].copy_from_slice(b"RGB ");
    assert_eq!(err(&p), Error::Header);
}

#[test]
fn the_tag_count() {
    let good = srgb_like();
    for count in [u32::MAX, 257, 1 << 31] {
        let mut p = good.clone();
        put32(&mut p, 128, count);
        assert_eq!(err(&p), Error::TooBig(Ceiling::Tags), "{count}");
    }
    // Under the cap but more than the profile holds.
    let mut p = good.clone();
    put32(&mut p, 128, 200);
    assert_eq!(err(&p), Error::Truncated);
    // The ceiling is the caller's.
    let tight = Limits {
        max_tags: 7,
        ..limits()
    };
    assert_eq!(
        run(&good, &tight).unwrap_err(),
        Error::TooBig(Ceiling::Tags)
    );
    let exact = Limits {
        max_tags: 8,
        ..limits()
    };
    run(&good, &exact).unwrap();
    // So is the input.
    let small = Limits {
        max_input: good.len() - 1,
        ..limits()
    };
    assert_eq!(
        run(&good, &small).unwrap_err(),
        Error::TooBig(Ceiling::Input)
    );
}

#[test]
fn tags_outside_the_profile() {
    let h = Hdr::default();
    // `parse` adds with `checked_add` in usize; on 64-bit the sum case is
    // simply past the size, and the overflow branch is for 32-bit targets.
    let end = table_end(1) as u32;
    let body = vec![0u8; 64];
    let cases: [(u32, u32); 9] = [
        (end + 64, 1),       // starts at the end
        (end, 65),           // runs one past
        (end + 100, 4),      // starts past
        (end, u32::MAX),     // a huge size
        (u32::MAX, 4),       // a huge offset
        (0xffff_fff0, 0x20), // the sum is past u32::MAX (it wraps in u32 arithmetic)
        (0, 16),             // inside the header
        (131, 4),            // inside the table
        (end - 1, 4),        // one byte short of the data
    ];
    for (o, n) in cases {
        let p = build_raw(&h, &[(*b"rXYZ", o, n)], &body);
        assert_eq!(err(&p), Error::TagRange(*b"rXYZ"), "{o} {n}");
    }
    // At the very end, empty, is fine to parse.
    let p = build_raw(&h, &[(*b"rXYZ", end + 64, 0)], &body);
    Profile::parse(&p, &limits()).unwrap();
}

#[test]
fn duplicates_and_overlaps() {
    let h = Hdr::default();
    let base = table_end(2) as u32;
    let body = vec![0u8; 64];
    // The same signature twice, even at the same place.
    let p = build_raw(&h, &[(*b"rXYZ", base, 20), (*b"rXYZ", base, 20)], &body);
    assert_eq!(err(&p), Error::TagDuplicate(*b"rXYZ"));
    // Partly overlapping, contained, same start and another size.
    for (a, b) in [
        ((base, 20), (base + 10, 20)),
        ((base, 40), (base + 10, 4)),
        ((base, 20), (base, 24)),
        ((base + 10, 20), (base, 20)),
    ] {
        let p = build_raw(&h, &[(*b"rXYZ", a.0, a.1), (*b"gXYZ", b.0, b.1)], &body);
        assert!(matches!(err(&p), Error::TagOverlap(_)), "{a:?} {b:?}");
    }
    // Side by side, and sharing the whole span, are both fine.
    let p = build_raw(
        &h,
        &[(*b"rXYZ", base, 20), (*b"gXYZ", base + 20, 20)],
        &body,
    );
    Profile::parse(&p, &limits()).unwrap();
    let p = build_raw(&h, &[(*b"rXYZ", base, 20), (*b"gXYZ", base, 20)], &body);
    Profile::parse(&p, &limits()).unwrap();
    // Three share, and a fourth that clips them is refused.
    let b3 = table_end(4) as u32;
    let p = build_raw(
        &h,
        &[
            (*b"rTRC", b3, 20),
            (*b"gTRC", b3, 20),
            (*b"bTRC", b3, 20),
            (*b"rXYZ", b3 + 8, 8),
        ],
        &body,
    );
    assert!(matches!(err(&p), Error::TagOverlap(_)));
}

#[test]
fn tags_too_short_for_their_type() {
    let mut x19 = xyz(0.1, 0.2, 0.3);
    x19.pop();
    let cases: Vec<([u8; 4], Vec<u8>)> = vec![
        (*b"rXYZ", x19.clone()),
        (*b"gXYZ", b"XYZ ".to_vec()),
        (*b"bXYZ", vec![1, 2]),
        (*b"bXYZ", vec![]),
        (*b"rTRC", vec![]),
        (*b"rTRC", b"curv\0\0\0".to_vec()),
        (*b"gTRC", b"curv\0\0\0\0".to_vec()),
        (*b"gTRC", b"curv\0\0\0\0\0\0\0".to_vec()),
        (*b"bTRC", curv_lying(100, 3)),
        (*b"bTRC", curv_lying(2, 1)),
        (*b"rTRC", b"para\0\0\0\0\0\x03\0".to_vec()),
        (*b"rTRC", para(3, &[2.4, 1.0, 0.0, 1.0])),
        (*b"rTRC", para(4, &[2.4, 1.0, 0.0, 1.0, 0.0, 0.0])),
        (*b"rTRC", para(0, &[])),
    ];
    for (tag, data) in cases {
        let p = with(tag, data.clone());
        assert_eq!(err(&p), Error::TagShort(tag), "{tag:?} {data:?}");
    }
}

#[test]
fn tags_of_the_wrong_type() {
    assert_eq!(err(&with(*b"rXYZ", srgb_trc())), Error::TagType(*b"rXYZ"));
    assert_eq!(
        err(&with(*b"gXYZ", sf32(&[1.0; 9]))),
        Error::TagType(*b"gXYZ")
    );
    assert_eq!(
        err(&with(*b"wtpt", sf32(&[1.0; 9]))),
        Error::TagType(*b"wtpt")
    );
    let mft = b"mft2\0\0\0\0\0\0\0\0".to_vec();
    assert_eq!(
        err(&with(*b"bTRC", mft)),
        Error::Unsupported(Unsupported::CurveType(*b"mft2"))
    );
    assert_eq!(
        err(&with(*b"rTRC", xyz(1.0, 1.0, 1.0))),
        Error::Unsupported(Unsupported::CurveType(*b"XYZ "))
    );
}

#[test]
fn curve_entry_counts() {
    for count in [65537u32, 1 << 24, u32::MAX] {
        let p = with(*b"rTRC", curv_lying(count, 4));
        assert_eq!(err(&p), Error::TooBig(Ceiling::Curve), "{count}");
    }
    // At the cap and present is fine.
    let tab = vec![0u16; 65536];
    run(&with(*b"rTRC", curv_table(&tab)), &limits()).unwrap();
    // The cap is the caller's.
    let tight = Limits {
        max_curve: 4,
        ..limits()
    };
    let five = with(*b"rTRC", curv_table(&[0, 1, 2, 3, 4]));
    assert_eq!(
        run(&five, &tight).unwrap_err(),
        Error::TooBig(Ceiling::Curve)
    );
    run(&with(*b"rTRC", curv_table(&[0, 1, 2, 3])), &tight).unwrap();
    // A count that the tag cannot hold is short, under the cap.
    assert_eq!(
        err(&with(*b"rTRC", curv_lying(60000, 10))),
        Error::TagShort(*b"rTRC")
    );
}

#[test]
fn para_that_cannot_work() {
    for func in [5u16, 6, 255, 0xffff] {
        let mut d = para(0, &[2.2]);
        d[8..10].copy_from_slice(&func.to_be_bytes());
        assert_eq!(
            err(&with(*b"rTRC", d)),
            Error::Unsupported(Unsupported::Para(func))
        );
    }
    // a = 0 divides in types 1 and 2, and only there.
    assert_eq!(
        err(&with(*b"rTRC", para(1, &[2.4, 0.0, 0.1]))),
        Error::Divide(*b"rTRC")
    );
    assert_eq!(
        err(&with(*b"gTRC", para(2, &[2.4, 0.0, 0.1, 0.0]))),
        Error::Divide(*b"gTRC")
    );
    run(
        &with(*b"rTRC", para(3, &[2.4, 0.0, 0.1, 0.5, 0.0])),
        &limits(),
    )
    .unwrap();
    run(
        &with(*b"rTRC", para(4, &[2.4, 0.0, 0.1, 0.5, 0.0, 0.0, 0.0])),
        &limits(),
    )
    .unwrap();
}

#[test]
fn para_extremes_make_a_whole_transform() {
    let mut seed = 7u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let vals = [i32::MIN, -65536, -1, 0, 1, 65536, i32::MAX];
    let counts = [1usize, 3, 4, 5, 7];
    for _ in 0..300 {
        let func = (next() % 5) as u16;
        let raw: Vec<i32> = (0..counts[func as usize])
            .map(|_| vals[next() as usize % vals.len()])
            .collect();
        let data = para_raw(func, &raw);
        let p = rgb_profile(&SRGB, &data);
        let mut px: Vec<u8> = (0..=255u8).flat_map(|v| [v, 255 - v, v / 2, 9]).collect();
        match run(&p, &limits()) {
            Ok(t) => t.apply(&mut px).unwrap(),
            Err(e) => assert!(matches!(e, Error::Divide(_)), "{func} {raw:?}: {e:?}"),
        }
    }
}

#[test]
fn colorants_that_cannot_make_a_matrix() {
    let z = [0.0; 3];
    let r = SRGB[0];
    let cases: [(Cols, MatrixFault); 6] = [
        ([z, z, z], MatrixFault::Singular),
        ([r, r, r], MatrixFault::Singular),
        (
            [r, [r[0] * 2.0, r[1] * 2.0, r[2] * 2.0], SRGB[2]],
            MatrixFault::Singular,
        ),
        (
            [SRGB[0], SRGB[1], [0.8211396, 0.9393831, 0.1110367]],
            MatrixFault::Singular,
        ),
        ([[30000.0, 1.0, 1.0], SRGB[1], SRGB[2]], MatrixFault::Range),
        ([SRGB[0], SRGB[1], [-32768.0, 1.0, 1.0]], MatrixFault::Range),
    ];
    for (c, want) in cases {
        let p = rgb_profile(&c, &srgb_trc());
        assert_eq!(err(&p), Error::Matrix(want), "{c:?}");
    }
    // The extreme of the encoding.
    let p = rgb_profile(&[[32767.99998, 1.0, 1.0], SRGB[1], SRGB[2]], &srgb_trc());
    assert_eq!(err(&p), Error::Matrix(MatrixFault::Range));
}

#[test]
fn profiles_that_are_valid_and_not_read() {
    let tags = rgb_tags(&SRGB, &srgb_trc());
    let spaced = |space: &[u8; 4], pcs: &[u8; 4]| {
        build(
            &Hdr {
                space: *space,
                pcs: *pcs,
                ..Hdr::default()
            },
            &tags,
        )
    };
    assert_eq!(
        err(&spaced(b"CMYK", b"Lab ")),
        Error::Unsupported(Unsupported::Cmyk)
    );
    assert_eq!(
        err(&spaced(b"Lab ", b"XYZ ")),
        Error::Unsupported(Unsupported::Space(kaiicc::Space::Lab))
    );
    assert_eq!(
        err(&spaced(b"XYZ ", b"XYZ ")),
        Error::Unsupported(Unsupported::Space(kaiicc::Space::Xyz))
    );
    assert_eq!(
        err(&spaced(b"HSV ", b"XYZ ")),
        Error::Unsupported(Unsupported::Space(kaiicc::Space::Other(*b"HSV ")))
    );
    // Matrix tags with a Lab PCS are not a matrix profile.
    assert_eq!(
        err(&spaced(b"RGB ", b"Lab ")),
        Error::Unsupported(Unsupported::Pcs(kaiicc::Space::Lab))
    );
    for class in [b"link", b"abst", b"nmcl"] {
        let p = build(
            &Hdr {
                class: *class,
                ..Hdr::default()
            },
            &tags,
        );
        assert!(
            matches!(err(&p), Error::Unsupported(Unsupported::Class(_))),
            "{class:?}"
        );
    }
    // A lookup-table profile, by tag: A2B0, A2B1 or A2B2 and no matrix tags.
    for lut in [b"A2B0", b"A2B1", b"A2B2"] {
        let p = build(&Hdr::default(), &[(*lut, b"mAB \0\0\0\0".to_vec())]);
        assert_eq!(err(&p), Error::Unsupported(Unsupported::Lut), "{lut:?}");
        let p = build(
            &Hdr {
                space: *b"GRAY",
                ..Hdr::default()
            },
            &[(*lut, b"mft2\0\0\0\0".to_vec())],
        );
        assert_eq!(err(&p), Error::Unsupported(Unsupported::Lut));
    }
    // Some of the matrix tags and a LUT is still a LUT profile.
    let mut half = tags[2..5].to_vec();
    half.push((*b"A2B0", b"mAB \0\0\0\0".to_vec()));
    assert_eq!(
        err(&build(&Hdr::default(), &half)),
        Error::Unsupported(Unsupported::Lut)
    );
}

#[test]
fn tags_that_are_missing() {
    let tags = rgb_tags(&SRGB, &srgb_trc());
    for (i, name) in [
        (2, b"rXYZ"),
        (3, b"gXYZ"),
        (4, b"bXYZ"),
        (5, b"rTRC"),
        (6, b"gTRC"),
        (7, b"bTRC"),
    ] {
        let mut t = tags.clone();
        t.remove(i);
        assert_eq!(err(&build(&Hdr::default(), &t)), Error::Missing(*name));
    }
    assert_eq!(err(&build(&Hdr::default(), &[])), Error::Missing(*b"rXYZ"));
    let gray = Hdr {
        space: *b"GRAY",
        ..Hdr::default()
    };
    assert_eq!(err(&build(&gray, &[])), Error::Missing(*b"kTRC"));
    // A gray device link: refused by class before its PCS is looked at.
    let odd = Hdr {
        space: *b"GRAY",
        class: *b"link",
        ..Hdr::default()
    };
    assert!(matches!(
        err(&build(&odd, &[(*b"kTRC", curv_identity())])),
        Error::Unsupported(Unsupported::Class(_))
    ));
}

#[test]
fn damage_to_every_byte() {
    let samples = [
        srgb_like(),
        p3_like(),
        gray22(),
        rgb_profile(&SRGB, &curv_table(&[0, 20000, 65535])),
        rgb_profile(&SRGB, &para(0, &[2.2])),
    ];
    let mut px: Vec<u8> = (0..=255u8)
        .flat_map(|v| [v, 255 - v, v ^ 0x55, v])
        .collect();
    for good in &samples {
        // Every cut is short of the declared size.
        for n in 0..good.len() {
            assert!(run(&good[..n], &limits()).is_err(), "cut at {n}");
        }
        for at in 0..good.len() {
            for how in [0x00u8, 0xff, 0x80, 0x01, 0x7f] {
                let mut p = good.clone();
                p[at] = how;
                if let Ok(t) = run(&p, &limits()) {
                    t.apply(&mut px).unwrap();
                    t.pixel([0, 0, 0]);
                    t.pixel([255, 255, 255]);
                }
            }
        }
    }
}

#[test]
fn imaginary_primaries_are_safe_to_use() {
    // The matrix is multiplied by, never inverted: a colorant with no or
    // negative luminance, or outside the gamut of real light, still gives a
    // finite, clipped answer.
    let z = [0.0; 3];
    for c in [
        [SRGB[0], [0.1, -0.5, 0.1], SRGB[2]],
        [SRGB[0], [0.1, 0.0, 0.1], SRGB[2]],
        [SRGB[0], SRGB[1], [-1.5, -1.5, 1.9]],
        [z, SRGB[1], SRGB[2]],
    ] {
        let t = run(&rgb_profile(&c, &srgb_trc()), &limits());
        let Ok(t) = t else {
            // A plane is the one thing refused.
            assert_eq!(c[0], z);
            continue;
        };
        let mut px: Vec<u8> = (0..=255u8)
            .flat_map(|v| [v, 255 - v, v ^ 0x55, 7])
            .collect();
        t.apply(&mut px).unwrap();
    }
}

#[test]
fn a_bad_wtpt_or_chad_is_reported_not_fatal() {
    let mut x19 = xyz(0.1, 0.2, 0.3);
    x19.pop();
    let cases: Vec<([u8; 4], Vec<u8>, bool)> = vec![
        (*b"wtpt", x19, true),
        (*b"wtpt", sf32(&[1.0; 9]), false),
        (*b"chad", sf32(&[1.0; 9])[..43].to_vec(), true),
        (*b"chad", b"sf".to_vec(), true),
        (*b"chad", xyz(1.0, 1.0, 1.0), false),
    ];
    for (tag, data, short) in cases {
        let p = with(tag, data);
        // The profile is read and transforms as it should.
        let t = run(&p, &limits()).unwrap();
        assert!(near(t.pixel([30, 60, 90]), [30, 60, 90], 1));
        let prof = Profile::parse(&p, &limits()).unwrap();
        let e = if tag == *b"wtpt" {
            prof.white_point().unwrap_err()
        } else {
            prof.chad().unwrap_err()
        };
        assert_eq!(
            e,
            if short {
                Error::TagShort(tag)
            } else {
                Error::TagType(tag)
            }
        );
    }
    // Absent is not an error.
    let tags = rgb_tags(&SRGB, &srgb_trc())[2..].to_vec();
    let p = build(&Hdr::default(), &tags);
    let prof = Profile::parse(&p, &limits()).unwrap();
    assert_eq!((prof.white_point(), prof.chad()), (Ok(None), Ok(None)));
}
