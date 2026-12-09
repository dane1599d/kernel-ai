//! Hostile arguments: each is a named error or a clamp, never a panic. The
//! workspace builds with `panic = "abort"` outside tests, so a panic here is a
//! failure of the test, not a caught one.

use kaimix::channels::*;
use kaimix::convert::*;
use kaimix::mix::{MAX_STREAMS, Mixer};
use kaimix::resample::*;
use kaimix::volume::*;
use kaimix::{Error, SAMPLE_LIMIT};

mod common;

#[test]
fn a_resampler_refuses_what_it_cannot_do_by_name() {
    let k = Kernel::new();
    let new = |a, b, c| Resampler::new(&k, a, b, c).map(|_| ());
    assert_eq!(new(0, 48_000, 2), Err(Error::Rate));
    assert_eq!(new(44_100, 0, 2), Err(Error::Rate));
    assert_eq!(new(0, 0, 2), Err(Error::Rate));
    assert_eq!(new(u32::MAX, 48_000, 2), Err(Error::Rate));
    assert_eq!(new(1, 1_000_000, 2), Err(Error::Rate));
    // 1:10^6 within the rate cap is still past 16:1.
    assert_eq!(new(1, 768_000, 2), Err(Error::Ratio));
    assert_eq!(new(768_000, 1, 2), Err(Error::Ratio));
    assert_eq!(new(1_000, 17_001, 1), Err(Error::Ratio));
    assert_eq!(new(17_001, 1_000, 1), Err(Error::Ratio));
    assert_eq!(new(48_000, 48_000, 0), Err(Error::Channels));
    assert_eq!(new(48_000, 48_000, MAX_CHANNELS + 1), Err(Error::Channels));
    assert_eq!(new(48_000, 48_000, usize::MAX), Err(Error::Channels));
    // The limits themselves are fine.
    assert!(new(16_000, 1_000, 1).is_ok());
    assert!(new(1_000, 16_000, 1).is_ok());
    assert!(new(MAX_RATE, MAX_RATE, MAX_CHANNELS).is_ok());
}

#[test]
fn a_ratio_that_is_not_a_number_or_not_sane_is_named() {
    let k = Kernel::new();
    let r = |x| Resampler::with_ratio(&k, x, 2).map(|_| ());
    assert_eq!(r(f64::NAN), Err(Error::NotFinite));
    assert_eq!(r(f64::INFINITY), Err(Error::NotFinite));
    assert_eq!(r(f64::NEG_INFINITY), Err(Error::NotFinite));
    for bad in [
        0.0,
        -0.0,
        -1.0,
        1e-6,
        1e6,
        16.0001,
        1.0 / 16.0001,
        f64::MIN_POSITIVE,
        f64::MAX,
    ] {
        assert_eq!(r(bad), Err(Error::Ratio), "{bad}");
    }
    assert!(r(16.0).is_ok());
    assert!(r(1.0 / 16.0).is_ok());
    assert!(r(1.0).is_ok());
    assert_eq!(
        Resampler::with_ratio(&k, 1.0, 0).map(|_| ()),
        Err(Error::Channels)
    );
}

#[test]
fn empty_and_odd_buffers() {
    let k = Kernel::new();
    let mut r = Resampler::new(&k, 44_100, 48_000, 2).unwrap();
    let mut out = [0.0f32; 8];
    assert_eq!(r.process(&[], &mut []), Ok(Progress::default()));
    assert_eq!(r.process(&[], &mut out), Ok(Progress::default()));
    // Odd lengths, either side: refused, nothing taken.
    assert_eq!(r.process(&[0.0; 3], &mut out), Err(Error::Misaligned));
    assert_eq!(r.process(&[0.0; 4], &mut out[..3]), Err(Error::Misaligned));
    assert_eq!(r.flush(&mut out[..5]), Err(Error::Misaligned));
    // No room for output: input is held, not lost, and nothing panics.
    let p = r.process(&[0.5; 400], &mut []).unwrap();
    assert!(p.read < 200 && p.written == 0);
    let p2 = r.process(&[0.5; 400][p.read * 2..], &mut out).unwrap();
    assert_eq!(p2.written, 4);
    // A flush with no room says it is not done.
    assert_eq!(r.flush(&mut []), Ok((0, false)));
    // After it, input is refused until a reset.
    assert_eq!(r.process(&[0.0; 2], &mut out), Err(Error::Flushed));
    r.reset();
    assert!(r.process(&[0.0; 2], &mut out).is_ok());
    // A flush of nothing is done and empty.
    let mut e = Resampler::new(&k, 44_100, 48_000, 2).unwrap();
    assert_eq!(e.flush(&mut out), Ok((0, true)));
}

#[test]
fn samples_that_are_not_numbers_are_silence_and_nothing_spreads() {
    let k = Kernel::new();
    let mut x = common::sine(44_100, 500.0, 0.5, 0.0, 0, 2_000);
    x[100] = f32::NAN;
    x[101] = f32::INFINITY;
    x[102] = f32::NEG_INFINITY;
    let y = common::run(&k, 44_100, 48_000, 1, &x);
    assert!(y.iter().all(|v| v.is_finite() && v.abs() < 1.0));
    // Huge but finite samples stay finite through the sum.
    let huge = vec![f32::MAX; 500];
    let y = common::run(&k, 44_100, 48_000, 1, &huge);
    assert_eq!(y.len(), 545);
    // Held to SAMPLE_LIMIT, the sum of 64 taps (which add to 1 within the
    // table's ripple) cannot pass twice it; removing the clamp would give inf.
    assert!(
        y.iter()
            .all(|v| v.is_finite() && v.abs() <= 2.0 * kaimix::SAMPLE_LIMIT)
    );
    // Subnormal samples are 0, so are the products of the tiniest gains.
    let tiny = vec![1.0e-40f32; 300];
    assert!(
        common::run(&k, 44_100, 48_000, 1, &tiny)
            .iter()
            .all(|v| *v == 0.0)
    );
    // The converters and converters' neighbours read the same way.
    let mut st = [9.0f32; 6];
    mono_to_stereo(&[f32::NAN, f32::INFINITY, f32::MAX], &mut st).unwrap();
    assert_eq!(st, [0.0, 0.0, 0.0, 0.0, SAMPLE_LIMIT, SAMPLE_LIMIT]);
    mono_to_stereo(&[1.0e-40], &mut st[..2]).unwrap();
    assert_eq!(st[..2], [0.0, 0.0]);
    let mut mono = [9.0f32; 2];
    stereo_to_mono(&[f32::MAX, f32::MAX, f32::NAN, 1.0e-40], &mut mono).unwrap();
    assert_eq!(mono, [SAMPLE_LIMIT, 0.0]);
    // Equal rates are a copy, read the same way.
    let mut same = Resampler::new(&k, 48_000, 48_000, 1).unwrap();
    let mut out = [9.0f32; 5];
    let p = same
        .process(&[0.5, f32::NAN, f32::INFINITY, 1.0e-40, -0.25], &mut out)
        .unwrap();
    assert_eq!((p.read, p.written), (5, 5));
    assert_eq!(out, [0.5, 0.0, 0.0, 0.0, -0.25]);
}

#[test]
fn the_mixer_caps_streams_and_checks_lengths() {
    let buf = [0.1f32; 8];
    let mut out = [9.0f32; 8];
    let m = Mixer::default();
    let many: Vec<&[f32]> = (0..MAX_STREAMS + 1).map(|_| &buf[..]).collect();
    assert_eq!(m.mix(&many, &mut out), Err(Error::TooManyStreams));
    assert_eq!(out, [9.0; 8]);
    assert!(m.mix(&many[..MAX_STREAMS], &mut out).is_ok());
    let many: Vec<&[f32]> = (0..usize::from(u8::MAX)).map(|_| &buf[..]).collect();
    assert_eq!(m.mix(&many, &mut out), Err(Error::TooManyStreams));
    out = [9.0; 8];
    assert_eq!(m.mix(&[&buf[..7]], &mut out), Err(Error::Length));
    assert_eq!(m.mix(&[&buf, &buf[..1]], &mut out), Err(Error::Length));
    assert_eq!(out, [9.0; 8]);
    assert_eq!(m.mix(&[&buf], &mut []), Err(Error::Length));
    assert_eq!(m.mix(&[], &mut []), Ok(Default::default()));
    // Samples that are not numbers are silence, and counted.
    let bad = [
        f32::NAN,
        f32::INFINITY,
        0.2,
        f32::NEG_INFINITY,
        0.0,
        0.0,
        0.0,
        0.0,
    ];
    let got = Mixer::new(1.0).unwrap().mix(&[&bad], &mut out).unwrap();
    assert_eq!(got.silenced, 3);
    assert_eq!(out[..4], [0.0, 0.0, 0.2, 0.0]);
    // Headroom: NaN and infinity are refused; others are clamped.
    assert_eq!(Mixer::new(f32::NAN), Err(Error::NotFinite));
    assert_eq!(Mixer::new(f32::INFINITY), Err(Error::NotFinite));
    assert_eq!(Mixer::new(7.0).unwrap().headroom(), 1.0);
    assert_eq!(Mixer::new(-7.0).unwrap().headroom(), 0.0);
    assert_eq!(Mixer::new(f32::MAX).unwrap().headroom(), 1.0);
    // Gigantic samples summed to infinity are still inside the clip.
    let big = [f32::MAX; 4];
    let mut o = [0.0f32; 4];
    Mixer::new(1.0)
        .unwrap()
        .mix(&[&big, &big, &big], &mut o)
        .unwrap();
    assert!(o.iter().all(|v| v.is_finite() && *v < 1.0));
}

#[test]
fn volume_refuses_nan_and_clamps_the_rest() {
    assert_eq!(Volume::new(0, 1.0, 100).err(), Some(Error::Channels));
    assert_eq!(
        Volume::new(MAX_CHANNELS + 1, 1.0, 100).err(),
        Some(Error::Channels)
    );
    assert!(Volume::new(MAX_CHANNELS, 1.0, 100).is_ok());
    assert_eq!(Volume::new(2, f32::NAN, 100).err(), Some(Error::NotFinite));
    assert_eq!(
        Volume::new(2, f32::INFINITY, 100).err(),
        Some(Error::NotFinite)
    );
    let mut v = Volume::new(2, 1.0, u32::MAX).unwrap();
    assert_eq!(v.set_gain(f32::NAN), Err(Error::NotFinite));
    assert_eq!(v.set_gain(f32::NEG_INFINITY), Err(Error::NotFinite));
    assert_eq!(v.target(), 1.0);
    v.set_gain(1e30).unwrap();
    assert_eq!(v.target(), MAX_GAIN);
    let mut odd = [1.0f32; 3];
    assert_eq!(v.apply(&mut odd), Err(Error::Misaligned));
    assert_eq!(odd, [1.0; 3]);
    v.apply(&mut []).unwrap();
    let mut bad = [f32::NAN, f32::INFINITY];
    v.apply(&mut bad).unwrap();
    assert_eq!(bad, [0.0, 0.0]);
    assert_eq!(db_to_gain(f32::NAN), Err(Error::NotFinite));
    // A ramp of u32::MAX is clamped, and still moves.
    let mut w = Volume::new(1, 0.0, u32::MAX).unwrap();
    w.set_gain(1.0).unwrap();
    let mut b = [1.0f32; 4];
    w.apply(&mut b).unwrap();
    assert!(b[0] > 0.0 && b[3] > b[0]);
}

#[test]
fn conversions_clamp_and_count() {
    // i24 out of range.
    let vals = [i32::MAX, i32::MIN, I24_MAX + 1, I24_MIN - 1, 5];
    let mut f = [0.0f32; 5];
    assert_eq!(i24_to_f32(&vals, &mut f), Ok(4));
    assert_eq!(f[1], -1.0);
    assert!(f[0] < 1.0 && f[0] > 0.999);
    // Lengths.
    assert_eq!(i24_to_f32(&vals, &mut f[..4]), Err(Error::Length));
    assert_eq!(i16_to_f32(&[0; 3], &mut [0.0; 2]), Err(Error::Length));
    assert_eq!(f32_to_i16(&[0.0; 3], &mut [0; 4], None), Err(Error::Length));
    assert_eq!(f32_to_i24(&[0.0; 3], &mut [0; 2]), Err(Error::Length));
    assert_eq!(
        i24_packed_to_f32(&[0; 7], &mut [0.0; 2]),
        Err(Error::Misaligned)
    );
    assert_eq!(
        i24_packed_to_f32(&[0; 6], &mut [0.0; 3]),
        Err(Error::Length)
    );
    assert_eq!(i24_packed_to_f32(&[], &mut []), Ok(()));
    // f32 down, read as every sample is: NaN and infinities are 0 (silence,
    // not full scale), huge finite values hold at the ends.
    let x = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        1e30,
        -1e30,
        1.0,
        -1.0,
        2.0,
    ];
    let mut o = [7i16; 8];
    let q = f32_to_i16(&x, &mut o, None).unwrap();
    assert_eq!(o, [0, 0, 0, 32767, -32768, 32767, -32768, 32767]);
    // 1e30, -1e30, 1.0 (32768 does not fit) and 2.0.
    assert_eq!(q.clipped, 4);
    let mut d = Dither::new(1);
    f32_to_i16(&x, &mut o, Some(&mut d)).unwrap();
    assert!(
        o[1] != 32767 && o[2] != -32768,
        "infinity is silence: {o:?}"
    );
    assert_eq!(o[3..5], [32767, -32768]);
    let mut o24 = [0i32; 8];
    let q = f32_to_i24(&x, &mut o24).unwrap();
    assert_eq!(o24, [0, 0, 0, I24_MAX, I24_MIN, I24_MAX, I24_MIN, I24_MAX]);
    assert_eq!(q.clipped, 4);
}

#[test]
fn channel_converters_name_their_errors() {
    assert_eq!(mono_to_stereo(&[0.0; 3], &mut [0.0; 5]), Err(Error::Length));
    assert_eq!(mono_to_stereo(&[0.0; 3], &mut [0.0; 7]), Err(Error::Length));
    assert_eq!(
        stereo_to_mono(&[0.0; 3], &mut [0.0; 1]),
        Err(Error::Misaligned)
    );
    assert_eq!(stereo_to_mono(&[0.0; 4], &mut [0.0; 3]), Err(Error::Length));
    let mut m = [5.0f32; 2];
    stereo_to_mono(&[f32::NAN, 1.0, f32::INFINITY, f32::NEG_INFINITY], &mut m).unwrap();
    assert_eq!(m, [0.5, 0.0]);
}

/// A deterministic spray of odd floats and lengths through every function:
/// whatever comes back is a value or an error, the outputs are finite, and
/// nothing panics.
#[test]
fn a_spray_of_strange_inputs_breaks_nothing() {
    let weird = [
        0.0f32,
        -0.0,
        1.0,
        -1.0,
        1e-40,
        f32::MIN_POSITIVE,
        f32::MAX,
        f32::MIN,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        0.5,
        -0.5,
        3.0e38,
    ];
    let mut seed = 0x1234_5678u32;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    let k = Kernel::new();
    let mut d = Dither::new(11);
    for round in 0..300 {
        let ch = 1 + next() as usize % MAX_CHANNELS;
        let (rin, rout) = [
            (44_100, 48_000),
            (48_000, 8_000),
            (8_000, 48_000),
            (1_000, 16_000),
        ][round % 4];
        let mut r = Resampler::new(&k, rin, rout, ch).unwrap();
        let mut v = Volume::new(ch, 1.0, 64).unwrap();
        for _ in 0..4 {
            let n = next() as usize % 300;
            let x: Vec<f32> = (0..n)
                .map(|_| weird[next() as usize % weird.len()])
                .collect();
            let mut y = vec![0.0f32; (next() as usize % 400) * ch];
            let aligned = x.len().is_multiple_of(ch);
            match r.process(&x, &mut y) {
                Ok(p) => {
                    assert!(aligned);
                    assert!(y[..p.written * ch].iter().all(|s| s.is_finite()));
                }
                Err(e) => assert!(!aligned && e == Error::Misaligned),
            }
            // The channel converters, too: finite out, whatever goes in.
            let mut st = vec![0.0f32; 2 * x.len()];
            mono_to_stereo(&x, &mut st).unwrap();
            assert!(st.iter().all(|s| s.is_finite()));
            let mut mo = vec![0.0f32; x.len() / 2];
            let _ = stereo_to_mono(&x[..x.len() / 2 * 2], &mut mo);
            assert!(mo.iter().all(|s| s.is_finite()));
            let mut z = x.clone();
            match v.apply(&mut z) {
                Ok(()) => assert!(z.iter().all(|s| s.is_finite())),
                // Refused: nothing was changed.
                Err(e) => {
                    assert_eq!(e, Error::Misaligned);
                    assert!(z.iter().zip(&x).all(|(a, b)| a.to_bits() == b.to_bits()));
                }
            }
            let _ = v.set_gain(weird[next() as usize % weird.len()]);
            v.set_muted(next() % 2 == 0);
            let mut o = vec![0i16; n];
            let _ = f32_to_i16(&x, &mut o, if round % 2 == 0 { Some(&mut d) } else { None });
            let mut o2 = vec![0.0f32; n];
            let _ = mix_pair(&x, &mut o2);
        }
    }
}

fn mix_pair(x: &[f32], out: &mut [f32]) -> Result<kaimix::mix::Mixed, Error> {
    let r = Mixer::new(0.5)?.mix(&[x, x], out)?;
    assert!(out.iter().all(|s| s.abs() < 1.0));
    Ok(r)
}
