//! LUT profiles: built here, matched against the matrix transform and a
//! reference pipeline.

mod common;
mod lutkit;
use common::*;
use kaiicc::{Error, Limits, Profile};
use lutkit::*;

fn tf(p: &[u8]) -> kaiicc::Transform {
    Profile::parse(p, &limits())
        .unwrap()
        .to_srgb()
        .unwrap_or_else(|e| panic!("{e:?}"))
}

/// Every pixel of a 9-step cube and the grays.
fn cube() -> Vec<[u8; 3]> {
    let mut v = Vec::new();
    for r in 0..9 {
        for g in 0..9 {
            for b in 0..9 {
                v.push([r, g, b].map(|x: u32| (x * 255 / 8) as u8));
            }
        }
    }
    v.extend((0..=255u8).map(|g| [g, g, g]));
    v
}

fn worst(a: &kaiicc::Transform, b: &kaiicc::Transform) -> i32 {
    cube()
        .iter()
        .map(|p| {
            let (x, y) = (a.pixel(*p), b.pixel(*p));
            (0..3)
                .map(|i| (x[i] as i32 - y[i] as i32).abs())
                .max()
                .unwrap()
        })
        .max()
        .unwrap()
}

/// The sRGB-like matrix profile's pipeline as an mAB: A curves and CLUT
/// identity, the sRGB curve as the M curves, the colorants as the matrix
/// (scaled to the u1Fixed15 encoding), B identity.
fn srgb_as_mab(grid: u8, precision: u8) -> Mab {
    let g = usize::from(grid);
    let id = clut_of(g, &|c| c.map(|v| (v * 65535.0).round() as u16));
    let k = 32768.0 / 65535.0;
    let mut m = [[0.0; 3]; 3];
    for (j, col) in SRGB.iter().enumerate() {
        for i in 0..3 {
            m[i][j] = col[i] * k;
        }
    }
    Mab {
        inputs: 3,
        outputs: 3,
        b: three(curv_identity()),
        matrix: mab_matrix(m, [0.0; 3]),
        m: three(srgb_trc()),
        clut: mab_clut(&[grid, grid, grid], precision, &id),
        a: three(curv_identity()),
        ..Mab::default()
    }
}

#[test]
fn an_mab_that_is_the_srgb_matrix_profile_matches_it_within_a_step() {
    let reference = tf(&srgb_like());
    for precision in [2, 1] {
        let p = rgb_lut(srgb_as_mab(2, precision).bytes(), *b"XYZ ");
        let t = tf(&p);
        let w = worst(&t, &reference);
        // 8-bit CLUT entries are an extra quantisation, still within 2.
        assert!(
            w <= if precision == 2 { 1 } else { 2 },
            "precision {precision}: {w}"
        );
    }
    // The same through a CLUT that is not trivially two points.
    let t = tf(&rgb_lut(srgb_as_mab(5, 2).bytes(), *b"XYZ "));
    assert!(worst(&t, &reference) <= 1);
}

#[test]
fn the_other_mab_shapes_work() {
    let reference = tf(&srgb_like());
    let k = 32768.0 / 65535.0;
    let mut m = [[0.0; 3]; 3];
    for (j, col) in SRGB.iter().enumerate() {
        for i in 0..3 {
            m[i][j] = col[i] * k;
        }
    }
    // B only, with the sRGB curve in the B slot, can't carry the matrix: a
    // matrix-and-curves shape does: M curves, matrix, B identity.
    let shape = Mab {
        inputs: 3,
        outputs: 3,
        b: three(curv_identity()),
        matrix: mab_matrix(m, [0.0; 3]),
        m: three(srgb_trc()),
        ..Mab::default()
    };
    assert!(worst(&tf(&rgb_lut(shape.bytes(), *b"XYZ ")), &reference) <= 1);
    // The matrix's offset term: X, Y, Z shifted a little, still decodable.
    let mut off = shape.clone();
    off.matrix = mab_matrix(m, [0.01, 0.0, 0.0]);
    let t = tf(&rgb_lut(off.bytes(), *b"XYZ "));
    assert_ne!(
        t.pixel([10, 10, 10]),
        tf(&rgb_lut(shape.bytes(), *b"XYZ ")).pixel([10, 10, 10])
    );
    // B curves only, as the identity (a v4 profile that is XYZ = device/1.99997).
    let b_only = Mab {
        inputs: 3,
        outputs: 3,
        b: three(curv_identity()),
        ..Mab::default()
    };
    let t = tf(&rgb_lut(b_only.bytes(), *b"XYZ "));
    assert_eq!(t.pixel([0, 0, 0]), [0, 0, 0]);
}

#[test]
fn an_identity_clut_passes_values_through() {
    // Device value v is the PCS's encoded XYZ v (so X = v * 65535/32768).
    for grid in [2usize, 3, 5, 17] {
        let id = clut_of(grid, &|c| c.map(|v| (v * 65535.0).round() as u16));
        let mab = Mab {
            inputs: 3,
            outputs: 3,
            b: three(curv_identity()),
            clut: mab_clut(&[grid as u8; 3], 2, &id),
            a: three(curv_identity()),
            ..Mab::default()
        };
        let t = tf(&rgb_lut(mab.bytes(), *b"XYZ "));
        let d = [
            [SRGB[0][0], SRGB[1][0], SRGB[2][0]],
            [SRGB[0][1], SRGB[1][1], SRGB[2][1]],
            [SRGB[0][2], SRGB[1][2], SRGB[2][2]],
        ];
        let di = inv3(d);
        for p in cube() {
            let x = p.map(|v| v as f64 / 255.0 * 65535.0 / 32768.0);
            let want = [0, 1, 2].map(|i| {
                let l = di[i][0] * x[0] + di[i][1] * x[1] + di[i][2] * x[2];
                (srgb_enc(l) * 255.0).round() as u8
            });
            assert!(
                near(t.pixel(p), want, 1),
                "grid {grid} {p:?}: {:?} vs {want:?}",
                t.pixel(p)
            );
        }
    }
}

#[test]
fn lut16_sampled_from_srgb_matches_the_matrix_profile() {
    let grid = 33usize;
    let clut = clut_of(grid, &|c| {
        let x = srgb_to_xyz(c);
        x.map(|v| (v * 32768.0).round().clamp(0.0, 65535.0) as u16)
    });
    let id = ramp16(2);
    let data = mft2(
        3,
        grid as u8,
        &[id.clone(), id.clone(), id.clone()],
        &clut,
        &[id.clone(), id.clone(), id],
    );
    let t = tf(&rgb_lut(data, *b"XYZ "));
    // 33 points sample the sRGB curve coarsely in the darks: within 2 steps
    // everywhere and within 1 above the darkest tenth.
    let reference = tf(&srgb_like());
    let mut dark = 0;
    for p in cube() {
        let (a, b) = (t.pixel(p), reference.pixel(p));
        let w = (0..3)
            .map(|i| (a[i] as i32 - b[i] as i32).abs())
            .max()
            .unwrap();
        assert!(w <= 2, "{p:?}: {a:?} {b:?}");
        if p.iter().all(|v| *v > 26) {
            assert!(w <= 1, "{p:?}: {a:?} {b:?}");
        } else {
            dark = dark.max(w);
        }
    }
    println!("darkest-tenth worst {dark}");
}

#[test]
fn lut16_with_input_and_output_tables() {
    // Input tables that are the sRGB decode, an identity-ish CLUT in linear
    // light (XYZ = colorants x linear), output tables identity.
    let n = 1024usize;
    let dec: Vec<u16> = (0..n)
        .map(|i| (srgb_dec(i as f64 / (n - 1) as f64) * 65535.0).round() as u16)
        .collect();
    let grid = 9usize;
    let clut = clut_of(grid, &|c| {
        let x = [0, 1, 2].map(|i| SRGB[0][i] * c[0] + SRGB[1][i] * c[1] + SRGB[2][i] * c[2]);
        x.map(|v| (v * 32768.0).round().clamp(0.0, 65535.0) as u16)
    });
    let id = ramp16(2);
    let data = mft2(
        3,
        grid as u8,
        &[dec.clone(), dec.clone(), dec],
        &clut,
        &[id.clone(), id.clone(), id],
    );
    let t = tf(&rgb_lut(data, *b"XYZ "));
    let reference = tf(&srgb_like());
    // The 9-point CLUT in linear light is coarse in the darks; mid and high
    // values are within 2 steps.
    for p in cube() {
        if p.iter().all(|v| *v > 40) {
            let (a, b) = (t.pixel(p), reference.pixel(p));
            assert!(near(a, b, 2), "{p:?}: {a:?} {b:?}");
        }
    }
}

#[test]
fn lut8_lab_round_trips_through_the_pcs() {
    let grid = 33usize;
    let clut: Vec<u8> = clut_of(grid, &|c| {
        let lab = xyz_to_lab(srgb_to_xyz(c));
        [
            (lab[0] / 100.0 * 65535.0).round() as u16,
            ((lab[1] + 128.0) / 255.0 * 65535.0).round() as u16,
            ((lab[2] + 128.0) / 255.0 * 65535.0).round() as u16,
        ]
    })
    .iter()
    .map(|v| ((*v as f64 / 257.0).round()) as u8)
    .collect();
    let id = vec![ramp8(), ramp8(), ramp8()];
    let t = tf(&lut_profile(
        *b"A2B0",
        mft1(3, grid as u8, &id, &clut, &id),
        *b"RGB ",
        *b"Lab ",
        2,
    ));
    // 8-bit Lab is a step of 0.39 L* and 1 a*/b*, which the sRGB curve's
    // steep darks and the gamut's edge magnify: no pixel is more than 24 off
    // (19 measured), and the average is within 2. The 16-bit test below is
    // the exact one.
    let (mut sum, mut n) = (0, 0);
    for p in cube() {
        let a = t.pixel(p);
        assert!(near(a, p, 24), "{p:?}: {a:?}");
        sum += (0..3)
            .map(|i| (a[i] as i32 - p[i] as i32).abs())
            .sum::<i32>();
        n += 3;
    }
    assert!(sum < 2 * n, "mean error {}", sum as f64 / n as f64);
    assert_eq!(t.pixel([255, 255, 255]), [255, 255, 255]);
    assert_eq!(t.pixel([0, 0, 0]), [0, 0, 0]);
}

#[test]
fn lut16_lab_round_trips_exactly_to_within_a_step() {
    // The legacy 16-bit Lab: L 0xFF00 is 100, a and b 0x8000 is 0.
    let grid = 33usize;
    let clut = clut_of(grid, &|c| {
        let lab = xyz_to_lab(srgb_to_xyz(c));
        [
            (lab[0] / 100.0 * 65280.0).round() as u16,
            ((lab[1] + 128.0) * 256.0).round().clamp(0.0, 65535.0) as u16,
            ((lab[2] + 128.0) * 256.0).round().clamp(0.0, 65535.0) as u16,
        ]
    });
    let id = ramp16(2);
    let data = mft2(
        3,
        grid as u8,
        &[id.clone(), id.clone(), id.clone()],
        &clut,
        &[id.clone(), id.clone(), id],
    );
    let t = tf(&lut_profile(*b"A2B1", data, *b"RGB ", *b"Lab ", 4));
    for p in cube() {
        let a = t.pixel(p);
        let edge = p.iter().any(|v| *v < 16);
        assert!(near(a, p, if edge { 3 } else { 2 }), "{p:?}: {a:?}");
    }
}

#[test]
fn lut16_lab_uses_the_legacy_encoding() {
    // Legacy: L 0xFF00 is 100, a/b 0x8000 is 0. A grid of 2 with a CLUT that is
    // white at one corner and black at the other three-channel diagonal.
    let clut = clut_of(2, &|c| {
        if c[0] > 0.5 && c[1] > 0.5 && c[2] > 0.5 {
            [0xFF00, 0x8000, 0x8000]
        } else {
            [0, 0x8000, 0x8000]
        }
    });
    let id = ramp16(2);
    let data = mft2(
        3,
        2,
        &[id.clone(), id.clone(), id.clone()],
        &clut,
        &[id.clone(), id.clone(), id],
    );
    let t = tf(&lut_profile(*b"A2B0", data, *b"RGB ", *b"Lab ", 2));
    assert_eq!(t.pixel([255, 255, 255]), [255, 255, 255]);
    assert_eq!(t.pixel([0, 0, 0]), [0, 0, 0]);
    let mid = t.pixel([255, 255, 0]);
    assert_eq!(mid[0], mid[1]);
    assert_eq!(mid[1], mid[2]);
}

#[test]
fn a_gray_lut_makes_neutral_pixels() {
    // One input: L* from the gray value, a = b = 0.
    let grid = 17usize;
    let clut: Vec<u16> = (0..grid)
        .flat_map(|i| [(i * 0xFF00 / (grid - 1)) as u16, 0x8000, 0x8000])
        .collect();
    let id = ramp16(2);
    let data = mft2(
        1,
        grid as u8,
        std::slice::from_ref(&id),
        &clut,
        &[id.clone(), id.clone(), id.clone()],
    );
    let t = tf(&lut_profile(*b"A2B0", data, *b"GRAY", *b"Lab ", 2));
    let mut last = 0;
    for v in 0..=255u8 {
        let p = t.pixel([v, 0, 9]);
        // D50 white through the sRGB matrix is neutral to within a step.
        assert!(near(p, [p[1]; 3], 1), "{v}: {p:?}");
        assert!(p[0] >= last);
        last = p[0];
    }
    assert_eq!((t.pixel([0, 0, 0])[0], t.pixel([255, 0, 0])[0]), (0, 255));
    // L* 50 (half the ramp) is sRGB 119.
    let mid = t.pixel([128, 0, 0])[0];
    assert!((i32::from(mid) - 119).abs() <= 2, "{mid}");
}

#[test]
fn a2b0_is_preferred_and_a_matrix_still_wins() {
    let good = srgb_as_mab(2, 2).bytes();
    // A2B0 of a good mAB with a broken A2B1: the first is read.
    let h = Hdr::default();
    let both = build(
        &h,
        &[(*b"A2B1", b"junk".to_vec()), (*b"A2B0", good.clone())],
    );
    assert!(Profile::parse(&both, &limits()).unwrap().to_srgb().is_ok());
    // With no A2B0, A2B1 is read.
    let only1 = build(&h, &[(*b"A2B1", good.clone())]);
    assert!(Profile::parse(&only1, &limits()).unwrap().to_srgb().is_ok());
    // Matrix tags and a junk LUT: the matrix is used.
    let mut tags = rgb_tags(&SRGB, &srgb_trc());
    tags.push((*b"A2B0", b"junk".to_vec()));
    let p = build(&h, &tags);
    assert!(Profile::parse(&p, &limits()).unwrap().to_srgb().is_ok());
    // And a LUT profile is a transform that applies to a buffer, alpha alone.
    let t = tf(&rgb_lut(good, *b"XYZ "));
    let mut px = vec![200, 100, 50, 77, 0, 0, 0, 255];
    t.apply(&mut px).unwrap();
    assert_eq!((px[3], px[7]), (77, 255));
    assert_eq!(&px[4..7], &[0, 0, 0]);
    assert_eq!(t.apply(&mut [0u8; 3]), Err(Error::Buffer));
}

#[test]
fn limits_apply_to_the_clut() {
    let p = rgb_lut(srgb_as_mab(9, 2).bytes(), *b"XYZ ");
    let tight = Limits {
        max_clut: 9 * 9 * 9 * 3 - 1,
        ..limits()
    };
    let r = Profile::parse(&p, &tight).unwrap().to_srgb();
    assert_eq!(r.unwrap_err(), Error::TooBig(kaiicc::Ceiling::Clut));
    let exact = Limits {
        max_clut: 9 * 9 * 9 * 3,
        ..limits()
    };
    assert!(Profile::parse(&p, &exact).unwrap().to_srgb().is_ok());
}

/// D50 and the reference medium's black, in XYZ.
const W: [f64; 3] = [0.9642, 1.0, 0.8249];
const K: [f64; 3] = [0.00336, 0.0034731, 0.00287];

/// What a version 4 perceptual table does to the sRGB-like pipeline: black goes
/// to the reference medium's black, white stays: `K + X (W - K) / W`.
fn perceptual(xyz: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|i| K[i] + xyz[i] * (W[i] - K[i]) / W[i])
}

/// `srgb_as_mab` with the perceptual lift: the matrix scaled by `(W - K) / W` and
/// the black as the offset.
fn perceptual_mab() -> Mab {
    let k = 32768.0 / 65535.0;
    let mut m = [[0.0; 3]; 3];
    for (j, col) in SRGB.iter().enumerate() {
        for i in 0..3 {
            m[i][j] = col[i] * k * (W[i] - K[i]) / W[i];
        }
    }
    Mab {
        matrix: mab_matrix(m, K.map(|v| v * k)),
        ..srgb_as_mab(2, 2)
    }
}

#[test]
fn a_v4_perceptual_table_renders_black_as_black() {
    let reference = tf(&srgb_like());
    // Read as A2B0 of a version 4 profile, the reference black is scaled back
    // to 0: black is (0, 0, 0), and the whole cube is the matrix profile's.
    let a2b0 = lut_profile(*b"A2B0", perceptual_mab().bytes(), *b"RGB ", *b"XYZ ", 4);
    let t = tf(&a2b0);
    assert_eq!(t.pixel([0, 0, 0]), [0, 0, 0]);
    assert_eq!(t.pixel([255, 255, 255]), [255, 255, 255]);
    assert!(worst(&t, &reference) <= 1, "{}", worst(&t, &reference));
    // So is A2B2 (saturation), and a gray 5 does not lift.
    let a2b2 = lut_profile(*b"A2B2", perceptual_mab().bytes(), *b"RGB ", *b"XYZ ", 4);
    assert_eq!(tf(&a2b2).pixel([0, 0, 0]), [0, 0, 0]);
    assert!(near(t.pixel([5, 5, 5]), reference.pixel([5, 5, 5]), 1));
    // A colorimetric table (A2B1) and a version 2 profile are not corrected: they
    // say what they mean, and a table that puts black at K shows it (11, 11, 11).
    for p in [
        lut_profile(*b"A2B1", perceptual_mab().bytes(), *b"RGB ", *b"XYZ ", 4),
        lut_profile(*b"A2B0", perceptual_mab().bytes(), *b"RGB ", *b"XYZ ", 2),
    ] {
        let black = tf(&p).pixel([0, 0, 0]);
        assert!(black.iter().all(|v| (9..=13).contains(v)), "{black:?}");
    }
}

#[test]
fn a_v4_perceptual_lab_table_renders_black_as_black() {
    // lut16 with a Lab PCS (legacy encoding), a 33-point CLUT of the lifted pipeline.
    let grid = 33usize;
    let clut = clut_of(grid, &|c| {
        let lab = xyz_to_lab(perceptual(srgb_to_xyz(c)));
        [
            (lab[0] / 100.0 * 65280.0).round() as u16,
            ((lab[1] + 128.0) * 256.0).round().clamp(0.0, 65535.0) as u16,
            ((lab[2] + 128.0) * 256.0).round().clamp(0.0, 65535.0) as u16,
        ]
    });
    let id = ramp16(2);
    let data = mft2(
        3,
        grid as u8,
        &[id.clone(), id.clone(), id.clone()],
        &clut,
        &[id.clone(), id.clone(), id],
    );
    let t = tf(&lut_profile(*b"A2B0", data.clone(), *b"RGB ", *b"Lab ", 4));
    assert_eq!(t.pixel([0, 0, 0]), [0, 0, 0]);
    assert_eq!(t.pixel([255, 255, 255]), [255, 255, 255]);
    for p in cube() {
        let a = t.pixel(p);
        let edge = p.iter().any(|v| *v < 16);
        assert!(near(a, p, if edge { 4 } else { 2 }), "{p:?}: {a:?}");
    }
    // The same table as A2B1 keeps the lift.
    let lifted = tf(&lut_profile(*b"A2B1", data, *b"RGB ", *b"Lab ", 4));
    assert!(lifted.pixel([0, 0, 0]).iter().all(|v| (9..=13).contains(v)));
}

#[test]
fn a_lab_pcs_profile_with_matrix_tags_is_read_by_its_table() {
    // Scanner and camera profiles: colorant and curve tags (which cannot say Lab)
    // beside a table that can.
    let grid = 17usize;
    let clut = clut_of(grid, &|c| {
        let lab = xyz_to_lab(srgb_to_xyz(c));
        [
            (lab[0] / 100.0 * 65280.0).round() as u16,
            ((lab[1] + 128.0) * 256.0).round().clamp(0.0, 65535.0) as u16,
            ((lab[2] + 128.0) * 256.0).round().clamp(0.0, 65535.0) as u16,
        ]
    });
    let id = ramp16(2);
    let data = mft2(
        3,
        grid as u8,
        &[id.clone(), id.clone(), id.clone()],
        &clut,
        &[id.clone(), id.clone(), id],
    );
    let mut tags = rgb_tags(&SRGB, &srgb_trc());
    tags.push((*b"A2B1", data));
    let h = Hdr {
        pcs: *b"Lab ",
        ..Hdr::default()
    };
    let t = tf(&build(&h, &tags));
    for p in [[0, 0, 0], [255, 255, 255], [200, 100, 50], [30, 160, 90]] {
        assert!(near(t.pixel(p), p, 4), "{p:?}: {:?}", t.pixel(p));
    }
    // With no table it is still the matrix path's refusal.
    let r = Profile::parse(&build(&h, &rgb_tags(&SRGB, &srgb_trc())), &limits())
        .unwrap()
        .to_srgb();
    assert_eq!(
        r.unwrap_err(),
        Error::Unsupported(kaiicc::Unsupported::Pcs(kaiicc::Space::Lab))
    );
}

#[test]
fn a_profile_with_matrix_tags_and_an_xyz_pcs_is_still_read_by_its_matrix() {
    // ICC 8.10 would take the table; the matrix is the colorimetric intent and
    // needs no black correction (see lib.rs). A lifted perceptual A2B0 beside
    // the matrix tags changes nothing.
    let mut tags = rgb_tags(&SRGB, &srgb_trc());
    tags.push((*b"A2B0", perceptual_mab().bytes()));
    let both = tf(&build(&Hdr::default(), &tags));
    let matrix = tf(&srgb_like());
    assert_eq!(worst(&both, &matrix), 0);
}
