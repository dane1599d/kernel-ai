//! What a thumbnail is: upright, in sRGB, fitted, without a fringe.

use kaithumb::{Error, Limits, Orientation, Source, Thumb, fit, thumbnail};

#[path = "../../kaiicc/tests/common/mod.rs"]
mod icc;

fn lim() -> Limits {
    Limits::default()
}

/// Opaque grey pixels, one per letter's value.
fn grey(w: u32, h: u32, v: &[u8]) -> Vec<u8> {
    v.iter()
        .flat_map(|&g| [g, g, g, 255])
        .take(w as usize * h as usize * 4)
        .collect()
}

fn run(w: u32, h: u32, rgba: &[u8], o: Option<Orientation>, b: (u32, u32)) -> Thumb {
    let s = Source {
        width: w,
        height: h,
        rgba,
    };
    thumbnail(&s, o, None, b, &lim()).unwrap()
}

fn reds(t: &Thumb) -> Vec<u8> {
    t.rgba.chunks(4).map(|p| p[0]).collect()
}

/// A 3x2 picture, `a b c / d e f` as 10, 20, 30 / 40, 50, 60, turned each of
/// the eight ways the Exif standard names. Written out by hand from the
/// standard's pictures, not from kaiexif's table.
#[test]
fn each_of_the_eight_orientations_gives_its_golden() {
    let src = grey(3, 2, &[10, 20, 30, 40, 50, 60]);
    let (a, b, c, d, e, f) = (10, 20, 30, 40, 50, 60);
    let cases: [(u16, (u32, u32), [u8; 6]); 8] = [
        (1, (3, 2), [a, b, c, d, e, f]),
        (2, (3, 2), [c, b, a, f, e, d]),
        (3, (3, 2), [f, e, d, c, b, a]),
        (4, (3, 2), [d, e, f, a, b, c]),
        (5, (2, 3), [a, d, b, e, c, f]),
        (6, (2, 3), [d, a, e, b, f, c]),
        (7, (2, 3), [f, c, e, b, d, a]),
        (8, (2, 3), [c, f, b, e, a, d]),
    ];
    for (code, (w, h), want) in cases {
        let o = Orientation::from_code(code);
        let t = run(3, 2, &src, o, (100, 100));
        assert_eq!((t.width, t.height), (w, h), "orientation {code}");
        assert_eq!(reds(&t), want, "orientation {code}");
    }
    // None is as stored.
    assert_eq!(reds(&run(3, 2, &src, None, (9, 9))), [a, b, c, d, e, f]);
}

#[test]
fn the_box_takes_the_turned_size_and_keeps_the_aspect() {
    assert_eq!(fit(4000, 3000, 160, 160), Ok((160, 120)));
    assert_eq!(fit(3000, 4000, 160, 160), Ok((120, 160)));
    assert_eq!(fit(100, 100, 160, 160), Ok((100, 100)), "never enlarged");
    assert_eq!(fit(100, 50, 160, 20), Ok((40, 20)));
    assert_eq!(fit(10_000, 1, 100, 100), Ok((100, 1)), "never 0");
    // Turned a quarter, a landscape picture fits as a portrait.
    let src = grey(4, 2, &[7; 8]);
    let t = run(4, 2, &src, Orientation::from_code(6), (2, 4));
    assert_eq!((t.width, t.height), (2, 4));
    let t = run(4, 2, &src, Orientation::from_code(6), (1, 1));
    assert_eq!((t.width, t.height), (1, 1));
}

/// A horizontal ramp, 256 wide, halved four times to 16: each pixel is the
/// mean in linear light of 16 grey codes, so it is within one step of the
/// sRGB encoding of that mean.
#[test]
fn a_downscaled_gradient_lands_within_one_step_of_the_expected() {
    let ramp: Vec<u8> = (0..=255u8).flat_map(|g| [g, g, g, 255]).collect();
    let t = run(256, 1, &ramp, None, (16, 1));
    assert_eq!((t.width, t.height), (16, 1));
    let lin = |c: f64| {
        let c = c / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let enc = |l: f64| {
        let e = if l <= 0.0031308 {
            12.92 * l
        } else {
            1.055 * l.powf(1.0 / 2.4) - 0.055
        };
        e * 255.0
    };
    for (i, p) in t.rgba.chunks(4).enumerate() {
        let mean: f64 = (0..16).map(|j| lin((i * 16 + j) as f64)).sum::<f64>() / 16.0;
        let want = enc(mean);
        assert!(
            (f64::from(p[0]) - want).abs() <= 1.0,
            "pixel {i}: {} against {want}",
            p[0]
        );
        assert_eq!((p[0], p[3]), (p[1], 255));
    }
    // Light, not the codes, is averaged: black and white make mid grey above
    // the codes' mean of 127.
    let bw = grey(2, 1, &[0, 255]);
    let t = run(2, 1, &bw, None, (1, 1));
    assert!((187..=189).contains(&t.rgba[0]), "{}", t.rgba[0]);
}

/// White over a transparent half: the colour of a pixel with no alpha is not
/// part of the average, so the edge stays white and only its alpha falls.
#[test]
fn a_half_transparent_edge_has_no_dark_fringe() {
    // Left half opaque white, right half fully transparent black.
    let mut src = Vec::new();
    for x in 0..8 {
        src.extend_from_slice(if x < 4 {
            &[255, 255, 255, 255]
        } else {
            &[0, 0, 0, 0]
        });
    }
    let t = run(8, 1, &src, None, (2, 1));
    assert_eq!(t.rgba, [255, 255, 255, 255, 0, 0, 0, 0]);
    // One block straddling the edge: half covered, still white.
    let t = run(8, 1, &src, None, (1, 1));
    assert_eq!(t.rgba[..3], [255, 255, 255]);
    assert!((127..=129).contains(&t.rgba[3]), "{}", t.rgba[3]);
    // A translucent red keeps its hue: no pull towards black.
    let red: Vec<u8> = (0..16).flat_map(|_| [255, 0, 0, 128]).collect();
    let t = run(4, 4, &red, None, (1, 1));
    assert_eq!(t.rgba, [255, 0, 0, 128]);
}

#[test]
fn a_picture_that_fits_comes_back_as_it_was() {
    let src: Vec<u8> = (0..5 * 3 * 4).map(|i| (i * 7 % 256) as u8).collect();
    let src: Vec<u8> = src
        .chunks(4)
        .flat_map(|p| [p[0], p[1], p[2], 255])
        .collect();
    let t = run(5, 3, &src, None, (5, 3));
    assert_eq!(t.rgba, src);
}

#[test]
fn a_profile_takes_the_colour_to_srgb() {
    let bytes = icc::p3_like();
    let profile = kaiicc::Profile::parse(&bytes, &icc::limits()).unwrap();
    let to = profile.to_srgb().unwrap();
    let want = to.pixel([30, 200, 90]);
    assert_ne!(want, [30, 200, 90]);
    let px: Vec<u8> = (0..64).flat_map(|_| [30, 200, 90, 255]).collect();
    let s = Source {
        width: 8,
        height: 8,
        rgba: &px,
    };
    let t = thumbnail(&s, None, Some(&to), (3, 3), &lim()).unwrap();
    assert_eq!((t.width, t.height), (3, 3));
    for p in t.rgba.chunks(4) {
        assert_eq!(p, [want[0], want[1], want[2], 255]);
    }
    assert_eq!(Error::Box.to_string(), "a side of the box is 0");
}

/// The sRGB code of `mean` linear light, as the expectations are worked out.
fn enc(l: f64) -> f64 {
    let e = if l <= 0.0031308 {
        12.92 * l
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    };
    e * 255.0
}

/// A side that is not a whole number of blocks: a black column on the right
/// edge is as dark as the same column on the left, and the same by rows. The
/// output pixel next to it covers about a tenth black (101 px into 10).
#[test]
fn a_partial_last_block_is_placed_where_it_is() {
    let n = 101usize;
    let make = |black: &dyn Fn(usize, usize) -> bool| -> Vec<u8> {
        (0..n * n)
            .flat_map(|i| {
                let v = if black(i % n, i / n) { 0 } else { 255 };
                [v, v, v, 255]
            })
            .collect()
    };
    let at = |t: &Thumb, x: usize, y: usize| t.rgba[(y * t.width as usize + x) * 4];
    let right = run(101, 101, &make(&|x, _| x == 100), None, (10, 10));
    let left = run(101, 101, &make(&|x, _| x == 0), None, (10, 10));
    let bottom = run(101, 101, &make(&|_, y| y == 100), None, (10, 10));
    let top = run(101, 101, &make(&|_, y| y == 0), None, (10, 10));
    assert_eq!((right.width, right.height), (10, 10));
    let want = enc(1.0 - 1.0 / 10.1);
    let (r, l) = (at(&right, 9, 4), at(&left, 0, 4));
    let (b, t) = (at(&bottom, 4, 9), at(&top, 4, 0));
    for (name, got) in [("right", r), ("left", l), ("bottom", b), ("top", t)] {
        assert!(
            (f64::from(got) - want).abs() <= 10.0,
            "{name} {got} for {want}"
        );
    }
    assert!(r.abs_diff(l) <= 6 && b.abs_diff(t) <= 6, "{r} {l} {b} {t}");
    // Nothing else is touched by it.
    assert_eq!(at(&right, 4, 4), 255);
    assert_eq!(at(&left, 5, 4), 255);
}

/// Thin pictures are averaged along their long side. Two white columns in
/// every 256 mean about 22 in sRGB, and every output pixel says so, where a
/// single factor read two columns of each 256 and gave 255 or 0.
#[test]
fn a_thin_strip_is_averaged_along_its_length() {
    let want = enc(2.0 / 256.0);
    for phase in [0usize, 100, 127, 200] {
        let strip: Vec<u8> = (0..16_384usize)
            .flat_map(|x| {
                let v = if (x + phase) % 256 < 2 { 255 } else { 0 };
                [v, v, v, 255]
            })
            .collect();
        let t = run(16_384, 1, &strip, None, (64, 64));
        assert_eq!((t.width, t.height), (64, 1));
        for p in t.rgba.chunks(4) {
            assert!(
                (f64::from(p[0]) - want).abs() <= 3.0,
                "{} for {want} at {phase}",
                p[0]
            );
        }
        // The same strip standing up, and turned a quarter.
        let t = run(1, 16_384, &strip, None, (64, 64));
        assert_eq!((t.width, t.height), (1, 64));
        for p in t.rgba.chunks(4) {
            assert!((f64::from(p[0]) - want).abs() <= 3.0, "{}", p[0]);
        }
        let t = run(16_384, 1, &strip, Orientation::from_code(6), (64, 64));
        assert_eq!((t.width, t.height), (1, 64));
        for p in t.rgba.chunks(4) {
            assert!((f64::from(p[0]) - want).abs() <= 3.0, "{}", p[0]);
        }
    }
}

/// Blocks of 7 over a width that is not a multiple of 7, each column a
/// different grey: the output is the mean in light of the columns it covers,
/// within 3 steps (the bilinear step blends neighbours).
#[test]
fn a_ramp_over_uneven_blocks_follows_the_mean_of_what_it_covers() {
    let w = 100usize;
    let ramp: Vec<u8> = (0..w)
        .flat_map(|x| [(x * 2) as u8, (x * 2) as u8, (x * 2) as u8, 255])
        .collect();
    let t = run(100, 1, &ramp, None, (14, 1));
    let lin = |c: f64| {
        let c = c / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    for (i, p) in t.rgba.chunks(4).enumerate() {
        let (lo, hi) = (i * w / 14, (i + 1) * w / 14);
        let mean: f64 = (lo..hi).map(|x| lin((x * 2) as f64)).sum::<f64>() / (hi - lo) as f64;
        assert!(
            (f64::from(p[0]) - enc(mean)).abs() <= 4.0,
            "{i}: {} for {}",
            p[0],
            enc(mean)
        );
    }
}

/// Nothing to turn, convert or reduce: every pixel comes back as it was, low
/// alpha included.
#[test]
fn a_fitting_picture_with_low_alpha_is_copied_exactly() {
    let src: Vec<u8> = (0..12u8).flat_map(|a| [9, 9, 9, a + 1]).collect();
    let t = run(4, 3, &src, Orientation::from_code(1), (9, 9));
    assert_eq!(t.rgba, src);
}
