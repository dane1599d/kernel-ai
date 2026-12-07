//! Tone curves against their formulas, and at the extremes.

mod common;
use common::*;
use kaiicc::{Curve, Error, Profile};

fn curve_of(data: Vec<u8>) -> Result<Vec<u8>, Error> {
    Ok(build(&Hdr::default(), &[(*b"rTRC", data)]))
}

fn eval_all(data: Vec<u8>, xs: &[f64]) -> Result<Vec<f64>, Error> {
    let p = curve_of(data)?;
    let prof = Profile::parse(&p, &limits())?;
    let c: Curve = prof.curve(*b"rTRC")?;
    Ok(xs.iter().map(|x| c.eval(*x)).collect())
}

/// What the file holds for `v`: an s15Fixed16.
fn q(v: f64) -> f64 {
    s15(v) as f64 / 65536.0
}

fn clip(y: f64) -> f64 {
    y.clamp(0.0, 1.0)
}

fn xs() -> Vec<f64> {
    (0..=200).map(|i| i as f64 / 200.0).collect()
}

fn check(func: u16, p: &[f64], formula: impl Fn(f64) -> f64) {
    let want: Vec<f64> = xs().iter().map(|x| clip(formula(*x))).collect();
    let got = eval_all(para(func, p), &xs()).unwrap();
    for ((x, w), g) in xs().iter().zip(&want).zip(&got) {
        assert!((w - g).abs() < 1e-9, "type {func} at {x}: {g} vs {w}");
    }
}

#[test]
fn para_type_0_is_a_power() {
    let g = q(2.2);
    check(0, &[2.2], |x| x.powf(g));
}

#[test]
fn para_type_1_has_a_floor_of_zero() {
    let (g, a, b) = (q(2.4), q(0.9), q(0.1));
    check(1, &[2.4, 0.9, 0.1], |x| {
        if x >= -b / a {
            (a * x + b).powf(g)
        } else {
            0.0
        }
    });
}

#[test]
fn para_type_2_has_a_floor_of_c() {
    let (g, a, b, c) = (q(2.0), q(0.8), q(0.2), q(0.05));
    check(2, &[2.0, 0.8, 0.2, 0.05], |x| {
        if x >= -b / a {
            (a * x + b).powf(g) + c
        } else {
            c
        }
    });
}

#[test]
fn para_type_3_is_the_srgb_shape() {
    let (g, a, b, c, d) = (
        q(2.4),
        q(1.0 / 1.055),
        q(0.055 / 1.055),
        q(1.0 / 12.92),
        q(0.04045),
    );
    check(
        3,
        &[2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045],
        |x| {
            if x >= d { (a * x + b).powf(g) } else { c * x }
        },
    );
    // And it is sRGB's decode, near enough.
    let got = eval_all(srgb_trc(), &[0.0, 0.02, 0.5, 1.0]).unwrap();
    for (x, g) in [0.0, 0.02, 0.5, 1.0].iter().zip(got) {
        assert!((srgb_dec(*x) - g).abs() < 1e-4, "{x}");
    }
}

#[test]
fn para_type_4_has_both_offsets() {
    let (g, a, b, c, d, e, f) = (
        q(2.4),
        q(1.0 / 1.055),
        q(0.055 / 1.055),
        q(1.0 / 12.92),
        q(0.04045),
        q(0.03),
        q(0.01),
    );
    let p = [
        2.4,
        1.0 / 1.055,
        0.055 / 1.055,
        1.0 / 12.92,
        0.04045,
        0.03,
        0.01,
    ];
    check(4, &p, |x| {
        if x >= d {
            (a * x + b).powf(g) + e
        } else {
            c * x + f
        }
    });
}

#[test]
fn curv_forms() {
    let xs = [0.0, 0.25, 0.5, 1.0];
    assert_eq!(eval_all(curv_identity(), &xs).unwrap(), xs);
    let g = eval_all(curv_gamma(1.8), &xs).unwrap();
    for (x, y) in xs.iter().zip(g) {
        assert!((x.powf(461.0 / 256.0) - y).abs() < 1e-9);
    }
    // Three entries: 0, a half, 1. A quarter is half way to the half.
    let t = eval_all(curv_table(&[0, 32768, 65535]), &xs).unwrap();
    assert!((t[1] - 16384.0 / 65535.0).abs() < 1e-9);
    assert!((t[2] - 32768.0 / 65535.0).abs() < 1e-9);
    assert_eq!((t[0], t[3]), (0.0, 1.0));
    // Past the ends and not a number: held to 0 to 1.
    let e = eval_all(
        curv_table(&[0, 65535]),
        &[-3.0, 7.0, f64::NAN, f64::INFINITY],
    )
    .unwrap();
    assert_eq!(e, [0.0, 1.0, 0.0, 1.0]);
}

#[test]
fn extremes_stay_finite_and_in_range() {
    let xs = [
        -1.0,
        0.0,
        1e-300,
        1e-12,
        0.25,
        0.5,
        1.0,
        2.0,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ];
    let vals = [i32::MIN, -65536, -1, 0, 1, 655, 65536, 1 << 20, i32::MAX];
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let counts = [1usize, 3, 4, 5, 7];
    let mut runs = 0;
    for func in 0..=4u16 {
        let n = counts[func as usize];
        // Every extreme in every place alone, all of them at once, then luck.
        let mut sets: Vec<Vec<i32>> = Vec::new();
        for &v in &vals {
            sets.push(vec![v; n]);
            for at in 0..n {
                let mut s = vec![65536; n];
                s[at] = v;
                sets.push(s);
            }
        }
        for _ in 0..4000 {
            sets.push((0..n).map(|_| vals[next() as usize % vals.len()]).collect());
        }
        for raw in sets {
            let data = para_raw(func, &raw);
            match eval_all(data, &xs) {
                Ok(ys) => {
                    runs += 1;
                    for y in ys {
                        assert!(
                            y.is_finite() && (0.0..=1.0).contains(&y),
                            "{func} {raw:?}: {y}"
                        );
                    }
                }
                // A divide by zero is named; nothing else may refuse these.
                Err(e) => assert!(
                    matches!(func, 1 | 2) && raw[1] == 0 && matches!(e, Error::Divide(_)),
                    "{func} {raw:?}: {e:?}"
                ),
            }
        }
    }
    assert!(runs > 10_000);
}
