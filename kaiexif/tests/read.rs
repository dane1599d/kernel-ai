//! Exif blocks in both byte orders and every container, read to known fields.

mod common;
use common::*;
use kaiexif::{DateTime, Gps, Orientation, Rational, Transform, read};

fn full() -> Parts {
    Parts {
        ifd0: vec![
            e(0x010f, ascii("  Kai Optics ")),
            e(0x0110, ascii("Model 1")),
            e(0x0112, V::Short(vec![6])),
            e(0x0132, ascii("2024:03:09 10:11:12")),
        ],
        exif: vec![
            e(0x829a, V::Rational(vec![(1, 250)])),
            e(0x829d, V::Rational(vec![(28, 10)])),
            e(0x8827, V::Short(vec![400])),
            e(0x9003, ascii("2024:02:29 23:59:58")),
            e(0x9010, ascii("+00:00")),
            e(0x9011, ascii("-07:30")),
            e(0x920a, V::Rational(vec![(2400, 100)])),
            e(0xa002, V::Long(vec![4032])),
            e(0xa003, V::Short(vec![3024])),
        ],
        gps: vec![
            e(1, ascii("N")),
            e(2, V::Rational(vec![(40, 1), (26, 1), (4630, 100)])),
            e(3, ascii("W")),
            e(4, V::Rational(vec![(79, 1), (58, 1), (5640, 100)])),
            e(5, V::Byte(vec![1])),
            e(6, V::Rational(vec![(125, 2)])),
        ],
        thumb: Some(vec![0xff, 0xd8, 9, 9, 9, 0xff, 0xd9]),
    }
}

#[test]
fn every_field_in_both_orders_and_every_container() {
    for le in [true, false] {
        let block = tiff(le, &full());
        for (name, file) in wrapped(&block) {
            let x = read(&file, &limits())
                .unwrap()
                .unwrap_or_else(|| panic!("{name}"));
            let at = format!("{name} le={le}");
            assert_eq!(x.make.as_deref(), Some("Kai Optics"), "{at}");
            assert_eq!(x.model.as_deref(), Some("Model 1"), "{at}");
            assert_eq!(x.orientation, Some(Orientation::Rotate90), "{at}");
            let when = DateTime {
                year: 2024,
                month: 2,
                day: 29,
                hour: 23,
                minute: 59,
                second: 58,
            };
            assert_eq!(x.date_time_original, Some(when), "{at}");
            assert_eq!(
                x.date_time.map(|d| (d.month, d.day, d.hour)),
                Some((3, 9, 10)),
                "{at}"
            );
            // OffsetTimeOriginal beats OffsetTime whichever comes first.
            assert_eq!(x.offset_minutes, Some(-450), "{at}");
            assert_eq!((x.pixel_x, x.pixel_y), (Some(4032), Some(3024)), "{at}");
            assert_eq!(x.exposure.time, Some(Rational { num: 1, den: 250 }), "{at}");
            assert_eq!(
                x.exposure.f_number,
                Some(Rational { num: 28, den: 10 }),
                "{at}"
            );
            assert_eq!(x.exposure.iso, Some(400), "{at}");
            assert_eq!(
                x.exposure.focal_length,
                Some(Rational {
                    num: 2400,
                    den: 100
                }),
                "{at}"
            );
            let gps = x.gps.unwrap();
            // 40 26 46.3 N, 79 58 56.4 W, 62.5 m below sea level.
            assert_eq!(gps.latitude_micro, Some(40_446_194), "{at}");
            assert_eq!(gps.longitude_micro, Some(-79_982_332), "{at}");
            assert_eq!(gps.altitude_milli, Some(-62_500), "{at}");
            assert_eq!(x.skipped, 0, "{at}");
            // The thumbnail's range is of the file it was read from.
            let t = x.thumbnail.clone().unwrap();
            assert_eq!(&file[t], &[0xff, 0xd8, 9, 9, 9, 0xff, 0xd9], "{at}");
        }
    }
}

#[test]
fn a_block_without_the_optional_ifds() {
    let p = Parts {
        ifd0: vec![e(0x0112, V::Short(vec![3]))],
        ..Parts::default()
    };
    for le in [true, false] {
        let x = read(&jpeg(&tiff(le, &p)), &limits()).unwrap().unwrap();
        assert_eq!(x.orientation, Some(Orientation::Rotate180));
        assert!(x.gps.is_none() && x.thumbnail.is_none() && x.make.is_none());
    }
}

#[test]
fn gps_is_read_apart_and_may_be_left_out() {
    let block = tiff(true, &full());
    let with = read(&block, &limits()).unwrap().unwrap();
    assert!(with.gps.is_some());
    assert_eq!(with.clone().without_gps().gps, None);
    // Not read at all: the other fields are the same and nothing was skipped.
    let off = kaiexif::Limits {
        gps: false,
        ..limits()
    };
    let without = read(&block, &off).unwrap().unwrap();
    assert_eq!(without.gps, None);
    assert_eq!(without, with.without_gps());
    // Only some of it: a latitude alone.
    let p = Parts {
        gps: vec![
            e(1, ascii("S")),
            e(2, V::Rational(vec![(10, 1), (0, 1), (0, 1)])),
        ],
        ..Parts::default()
    };
    let g = read(&tiff(false, &p), &limits())
        .unwrap()
        .unwrap()
        .gps
        .unwrap();
    assert_eq!(
        g,
        Gps {
            latitude_micro: Some(-10_000_000),
            ..Gps::default()
        }
    );
}

#[test]
fn the_eight_orientations_and_their_transforms() {
    use Orientation::*;
    // (code, orientation, flip, rotate clockwise after the flip, swaps axes)
    let table = [
        (1, Normal, false, 0, false),
        (2, MirrorHorizontal, true, 0, false),
        (3, Rotate180, false, 180, false),
        (4, MirrorVertical, true, 180, false),
        (5, Transpose, true, 270, true),
        (6, Rotate90, false, 90, true),
        (7, Transverse, true, 90, true),
        (8, Rotate270, false, 270, true),
    ];
    for (code, o, flip, rotate, swaps) in table {
        assert_eq!(Orientation::from_code(code), Some(o));
        assert_eq!(o.code(), code);
        let t = o.transform();
        assert_eq!(t, Transform { flip, rotate });
        assert_eq!(t.swaps_axes(), swaps);
        let p = Parts {
            ifd0: vec![e(0x0112, V::Short(vec![code]))],
            ..Parts::default()
        };
        assert_eq!(
            read(&tiff(true, &p), &limits())
                .unwrap()
                .unwrap()
                .orientation,
            Some(o)
        );
    }
    assert_eq!(Orientation::from_code(0), None);
    assert_eq!(Orientation::from_code(9), None);
}

/// The transform really does what the table says, on a 2x3 image's corners:
/// each orientation is "the stored image seen from its named corner".
#[test]
fn the_transforms_move_the_corner_pixels_as_exif_describes() {
    // Stored 3 wide x 2 tall; (x, y) from the top left. Returns where (0, 0),
    // the stored top left, lands after the turn.
    fn apply(t: Transform, w: i32, h: i32, x: i32, y: i32) -> (i32, i32, i32, i32) {
        let (x, y, w, h) = if t.flip {
            (w - 1 - x, y, w, h)
        } else {
            (x, y, w, h)
        };
        match t.rotate {
            0 => (x, y, w, h),
            90 => (h - 1 - y, x, h, w),
            180 => (w - 1 - x, h - 1 - y, w, h),
            _ => (y, w - 1 - x, h, w),
        }
    }
    // Where the stored top left should show, per the Exif definition: the
    // orientation names where the stored row 0 and column 0 are.
    let want_top_left = |code: u16, w: i32, h: i32| match code {
        1 => (0, 0),         // top left
        2 => (w - 1, 0),     // top right
        3 => (w - 1, h - 1), // bottom right
        4 => (0, h - 1),     // bottom left
        5 => (0, 0),         // left top
        6 => (h - 1, 0),     // right top
        7 => (h - 1, w - 1), // right bottom
        _ => (0, w - 1),     // left bottom
    };
    // The stored bottom right (2, 1) is the second corner checked: it must
    // land opposite the first, and the size must swap exactly when the
    // transform says so.
    let opposite = |code: u16, w: i32, h: i32| {
        let (x, y) = want_top_left(code, w, h);
        let (nw, nh) = if matches!(code, 5..=8) {
            (h, w)
        } else {
            (w, h)
        };
        (nw - 1 - x, nh - 1 - y)
    };
    for code in 1..=8u16 {
        let t = Orientation::from_code(code).unwrap().transform();
        let (x, y, nw, nh) = apply(t, 3, 2, 0, 0);
        assert_eq!((x, y), want_top_left(code, 3, 2), "orientation {code}");
        assert_eq!((nw, nh) == (2, 3), t.swaps_axes(), "orientation {code}");
        assert_eq!(
            (nw, nh),
            if matches!(code, 5..=8) {
                (2, 3)
            } else {
                (3, 2)
            }
        );
        let (x, y, ..) = apply(t, 3, 2, 2, 1);
        assert_eq!((x, y), opposite(code, 3, 2), "bottom right of {code}");
    }
}

#[test]
fn text_and_numbers_are_checked() {
    let p = Parts {
        ifd0: vec![
            e(0x010f, ascii("Ünï Cámara")),
            e(0x0110, ascii("no terminator")),
            e(0x0132, ascii("2023:02:29 00:00:00")),
        ],
        exif: vec![
            e(0x9003, ascii("0000:00:00 00:00:00")),
            e(0x9011, ascii("+15:00")),
            e(0xa002, V::Short(vec![7])),
        ],
        ..Parts::default()
    };
    let x = read(&tiff(true, &p), &limits()).unwrap().unwrap();
    assert_eq!(x.make.as_deref(), Some("Ünï Cámara"));
    // Not a day (2023 is not a leap year), a zero date, a zone past 14 hours.
    assert_eq!(
        (x.date_time, x.date_time_original, x.offset_minutes),
        (None, None, None)
    );
    assert_eq!(x.skipped, 3);
    assert_eq!(x.pixel_x, Some(7));
    // Text with no NUL is taken whole.
    let raw_text = Parts {
        ifd0: vec![e(0x0110, V::Raw(2, 5, b"Alpha".to_vec()))],
        ..Parts::default()
    };
    assert_eq!(
        read(&tiff(false, &raw_text), &limits())
            .unwrap()
            .unwrap()
            .model
            .as_deref(),
        Some("Alpha")
    );
    // The first of a repeated tag wins.
    let twice = Parts {
        ifd0: vec![e(0x0110, ascii("first")), e(0x0110, ascii("second"))],
        ..Parts::default()
    };
    assert_eq!(
        read(&tiff(true, &twice), &limits())
            .unwrap()
            .unwrap()
            .model
            .as_deref(),
        Some("first")
    );
}

#[test]
fn files_without_exif_are_none() {
    let nothing_jpeg = [
        0xff, 0xd8, 0xff, 0xdb, 0, 4, 1, 2, 0xff, 0xda, 0, 2, 1, 0xff, 0xd9,
    ];
    assert_eq!(read(&nothing_jpeg, &limits()), Ok(None));
    // An APP1 that is XMP, not Exif, is passed over.
    let mut xmp = vec![0xff, 0xd8, 0xff, 0xe1, 0, 12];
    xmp.extend(b"http://ns\0");
    xmp.extend([0xff, 0xd9]);
    assert_eq!(read(&xmp, &limits()), Ok(None));
    let png = png(&tiff(true, &Parts::default()));
    let mut no_exif = png[..8 + 25].to_vec(); // signature and IHDR
    no_exif.extend([0, 0, 0, 0, b'I', b'E', b'N', b'D', 0, 0, 0, 0]);
    assert_eq!(read(&no_exif, &limits()), Ok(None));
    let mut w = webp(&[]);
    w.truncate(12 + 18); // RIFF header and the VP8X chunk
    w[4..8].copy_from_slice(&22u32.to_le_bytes());
    assert_eq!(read(&w, &limits()), Ok(None));
}

#[test]
fn a_block_after_the_exif_prefix_in_png_and_webp_and_bare_with_it() {
    let block = tiff(
        true,
        &Parts {
            ifd0: vec![e(0x0112, V::Short(vec![8]))],
            ..Parts::default()
        },
    );
    let prefixed = [b"Exif\0\0".as_slice(), &block].concat();
    for file in [png(&prefixed), webp(&prefixed), prefixed.clone()] {
        let x = read(&file, &limits()).unwrap().unwrap();
        assert_eq!(x.orientation, Some(Orientation::Rotate270));
    }
}

#[test]
fn text_that_hides_or_reorders_is_dropped() {
    // The right-to-left override, the isolates, a zero-width space, the
    // byte-order mark, a line separator and a C1 control are cut out of a
    // make and a model, so a photo cannot reorder or hide the panel's text.
    let hostile =
        "Ca\u{202E}no\u{200B}n\u{2066}\u{2067}\u{2068}\u{2069} \u{FEFF}EOS\u{2028}\u{0085} R5";
    let p = Parts {
        ifd0: vec![
            e(0x010f, ascii(hostile)),
            e(0x0110, ascii("\u{200B}\u{202E} ")),
        ],
        ..Parts::default()
    };
    let x = read(&tiff(true, &p), &limits()).unwrap().unwrap();
    assert_eq!(x.make.as_deref(), Some("Canon EOS R5"));
    assert_eq!(x.model, None, "nothing left is none");
    // What stays: accents, other scripts, and ordinary spaces.
    let p = Parts {
        ifd0: vec![
            e(0x010f, ascii("日本 カメラ")),
            e(0x0110, ascii("Ünï\u{00AD}Cám")),
        ],
        ..Parts::default()
    };
    let x = read(&tiff(false, &p), &limits()).unwrap().unwrap();
    assert_eq!(x.make.as_deref(), Some("日本 カメラ"));
    assert_eq!(
        x.model.as_deref(),
        Some("ÜnïCám"),
        "a soft hyphen draws nothing"
    );
    // Still refused whole: an ASCII control byte.
    let p = Parts {
        ifd0: vec![e(0x010f, ascii("Ca\u{1}non"))],
        ..Parts::default()
    };
    let x = read(&tiff(true, &p), &limits()).unwrap().unwrap();
    assert_eq!(x.make, None);
    assert_eq!(x.skipped, 1);
}
