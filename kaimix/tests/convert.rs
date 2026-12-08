//! Conversions: exact where they can be, dither where it matters.

use kaimix::channels::{mono_to_stereo, stereo_to_mono};
use kaimix::convert::*;

mod common;

#[test]
fn every_i16_goes_up_and_back_exactly() {
    let all: Vec<i16> = (i16::MIN..=i16::MAX).collect();
    let mut f = vec![0.0f32; all.len()];
    i16_to_f32(&all, &mut f).unwrap();
    assert_eq!(f[0], -1.0);
    assert!(f.iter().all(|v| (-1.0..1.0).contains(v)));
    let mut back = vec![0i16; all.len()];
    let q = f32_to_i16(&f, &mut back, None).unwrap();
    assert_eq!(back, all);
    assert_eq!(q.clipped, 0);
}

#[test]
fn i24_in_an_i32_and_packed_agree_and_round_trip() {
    let vals = [
        I24_MIN,
        I24_MIN + 1,
        -256,
        -1,
        0,
        1,
        255,
        256,
        1 << 20,
        I24_MAX - 1,
        I24_MAX,
    ];
    let mut f = [0.0f32; 11];
    assert_eq!(i24_to_f32(&vals, &mut f).unwrap(), 0);
    assert_eq!(f[0], -1.0);
    assert!(f[10] < 1.0);
    let mut back = [0i32; 11];
    f32_to_i24(&f, &mut back).unwrap();
    assert_eq!(back, vals);
    let bytes: Vec<u8> = vals
        .iter()
        .flat_map(|v| v.to_le_bytes()[..3].to_vec())
        .collect();
    let mut p = [0.0f32; 11];
    i24_packed_to_f32(&bytes, &mut p).unwrap();
    assert_eq!(p, f);
}

#[test]
fn dither_is_deterministic_triangular_and_zero_mean() {
    let (mut a, mut b) = (Dither::new(7), Dither::new(7));
    let n = 1_000_000;
    let (mut sum, mut sq, mut max) = (0.0f64, 0.0f64, 0.0f32);
    for _ in 0..n {
        let (x, y) = (a.tpdf(), b.tpdf());
        assert_eq!(x, y);
        sum += x as f64;
        sq += (x as f64).powi(2);
        max = max.max(x.abs());
    }
    assert!((sum / n as f64).abs() < 2e-3);
    // The variance of the sum of two uniform(-1/2, 1/2) is 1/6.
    assert!((sq / n as f64 - 1.0 / 6.0).abs() < 2e-3);
    assert!(max < 1.0);
    // A seed of 0 is a seed, not a stuck generator.
    let mut z = Dither::new(0);
    assert_ne!(z.tpdf(), z.tpdf());
    assert_eq!(Dither::new(0).tpdf(), Dither::new(1).tpdf());
    assert_ne!(Dither::new(1).tpdf(), Dither::new(2).tpdf());
}

#[test]
fn the_same_input_and_seed_give_the_same_samples() {
    let x = common::sine(48_000, 997.0, 0.5, 0.0, 0, 4_800);
    let (mut a, mut b, mut c) = (vec![0i16; 4_800], vec![0i16; 4_800], vec![0i16; 4_800]);
    f32_to_i16(&x, &mut a, Some(&mut Dither::new(5))).unwrap();
    f32_to_i16(&x, &mut b, Some(&mut Dither::new(5))).unwrap();
    f32_to_i16(&x, &mut c, Some(&mut Dither::new(6))).unwrap();
    assert_eq!(a, b);
    assert_ne!(a, c);
}

#[test]
fn dither_makes_the_error_the_same_whatever_the_signal() {
    // Rounding alone is 1/12 LSB^2 on a busy signal; with TPDF it is 1/4.
    let x = common::sine(48_000, 997.3, 0.7, 0.1, 0, 480_000);
    let mut out = vec![0i16; x.len()];
    f32_to_i16(&x, &mut out, Some(&mut Dither::new(1))).unwrap();
    let mse = x
        .iter()
        .zip(&out)
        .map(|(a, b)| (*b as f64 - *a as f64 * 32768.0).powi(2))
        .sum::<f64>()
        / x.len() as f64;
    assert!((mse - 0.25).abs() < 0.01, "{mse}");
    f32_to_i16(&x, &mut out, None).unwrap();
    let mse = x
        .iter()
        .zip(&out)
        .map(|(a, b)| (*b as f64 - *a as f64 * 32768.0).powi(2))
        .sum::<f64>()
        / x.len() as f64;
    assert!((mse - 1.0 / 12.0).abs() < 0.01, "{mse}");
}

#[test]
fn a_signal_under_one_lsb_survives_only_with_dither() {
    // A 1 kHz tone of 0.3 LSB: plain rounding makes silence.
    let x = common::sine(48_000, 1_000.0, 0.3 / 32768.0, 0.0, 0, 48_000);
    let mut out = vec![0i16; x.len()];
    f32_to_i16(&x, &mut out, None).unwrap();
    assert!(out.iter().all(|v| *v == 0));
    f32_to_i16(&x, &mut out, Some(&mut Dither::new(3))).unwrap();
    let o: Vec<f32> = out.iter().map(|v| *v as f32).collect();
    let tone = common::amplitude_at(&o, 48_000, 1_000.0);
    assert!((tone - 0.3).abs() < 0.03, "{tone}");
}

#[test]
fn i24_down_to_i16_is_rounded_dithered_and_clamped() {
    let x = [0, 128, 127, -128, -129, I24_MAX, I24_MIN, 1 << 30, i32::MIN];
    let mut o = [0i16; 9];
    let q = i24_to_i16(&x, &mut o, None).unwrap();
    // 128/256 rounds away from zero, as roundf does.
    assert_eq!(o, [0, 1, 0, -1, -1, 32767, -32768, 32767, -32768]);
    // The top i24 rounds to 32768 and the clamped 1<<30 is the same value.
    assert_eq!(q.clipped, 2);
    let mut d = Dither::new(9);
    let q = i24_to_i16(&[0; 1000], &mut [0i16; 1000], Some(&mut d)).unwrap();
    assert_eq!(q.clipped, 0);
}

#[test]
fn mono_and_stereo() {
    let mut s = [0.0; 6];
    mono_to_stereo(&[0.1, -0.2, 0.3], &mut s).unwrap();
    assert_eq!(s, [0.1, 0.1, -0.2, -0.2, 0.3, 0.3]);
    let mut m = [0.0; 3];
    stereo_to_mono(&s, &mut m).unwrap();
    assert_eq!(m, [0.1, -0.2, 0.3]);
    stereo_to_mono(&[1.0, -1.0, 1.0, 1.0], &mut m[..2]).unwrap();
    assert_eq!(m[..2], [0.0, 1.0]);
    // Empty is fine.
    mono_to_stereo(&[], &mut []).unwrap();
    stereo_to_mono(&[], &mut []).unwrap();
}

#[test]
fn an_i32_at_a_source_depth_goes_to_full_scale() {
    // 8, 12, 16, 20 and 24 bits, as kaiaudio hands them over.
    for bits in [8u8, 12, 16, 20, 24, 32] {
        let max = (1i64 << (bits - 1)) - 1;
        let min = -(1i64 << (bits - 1));
        let v = [min as i32, -1, 0, 1, max as i32];
        let mut f = [0.0f32; 5];
        assert_eq!(i32_to_f32(&v, bits, &mut f), Ok(0));
        assert_eq!(f[0], -1.0, "{bits}");
        assert_eq!(f[2], 0.0);
        assert!(f[4] > 0.99 && f[4] <= 1.0);
        // Depth 16 is i16_to_f32's answer; 24 is i24_to_f32's.
        if bits == 16 {
            let mut g = [0.0f32; 5];
            i16_to_f32(&v.map(|x| x as i16), &mut g).unwrap();
            assert_eq!(f, g);
        }
        if bits == 24 {
            let mut g = [0.0f32; 5];
            i24_to_f32(&v, &mut g).unwrap();
            assert_eq!(f, g);
        }
    }
    // A 20-bit sample is not 24 dB quiet: full scale is 2^19.
    let mut f = [0.0f32; 1];
    i32_to_f32(&[1 << 18], 20, &mut f).unwrap();
    assert_eq!(f[0], 0.5);
    // Out of the depth's range: clamped and counted.
    let mut f = [0.0f32; 4];
    assert_eq!(i32_to_f32(&[128, -129, 127, -128], 8, &mut f), Ok(2));
    assert_eq!(f, [127.0 / 128.0, -1.0, 127.0 / 128.0, -1.0]);
    assert_eq!(i32_to_f32(&[i32::MAX, i32::MIN], 32, &mut f[..2]), Ok(0));
    // Depths that are not.
    assert_eq!(i32_to_f32(&[0], 0, &mut f[..1]), Err(kaimix::Error::Depth));
    assert_eq!(i32_to_f32(&[0], 33, &mut f[..1]), Err(kaimix::Error::Depth));
    assert_eq!(
        i32_to_f32(&[0], 255, &mut f[..1]),
        Err(kaimix::Error::Depth)
    );
    assert_eq!(
        i32_to_f32(&[0, 0], 16, &mut f[..1]),
        Err(kaimix::Error::Length)
    );
    assert_eq!(i32_to_f32(&[], 16, &mut []), Ok(0));
    assert_eq!(i32_to_f32(&[0], 1, &mut f[..1]), Ok(1 - 1));
}

#[test]
fn i24_to_i16_counts_its_clamped_input() {
    let x = [0, I24_MAX + 1, I24_MIN - 1, i32::MAX, 5];
    let mut o = [0i16; 5];
    let q = i24_to_i16(&x, &mut o, None).unwrap();
    assert_eq!(q.clamped_input, 3);
    assert_eq!(o[3], 32767);
    // An in-range input at the top is not clamped, though it clips going down.
    let q = i24_to_i16(&[I24_MAX], &mut o[..1], None).unwrap();
    assert_eq!((q.clamped_input, q.clipped), (0, 1));
}
