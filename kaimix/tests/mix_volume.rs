//! The mixer's headroom and clip, and the volume's ramps.

use kaimix::mix::{KNEE, MAX_STREAMS, Mixer, soft_clip};
use kaimix::volume::{MAX_GAIN, MIN_RAMP, Volume, db_to_gain};

mod common;

/// The shortest ramp is not a click: 5 ms at 48 kHz.
const _: () = assert!(MIN_RAMP >= 240);

#[test]
fn streams_sum_with_the_headroom() {
    let a = common::sine(48_000, 440.0, 0.3, 0.0, 0, 4_800);
    let b = common::sine(48_000, 660.0, 0.2, 1.0, 0, 4_800);
    let mut out = vec![0.0; 4_800];
    let m = Mixer::default().mix(&[&a, &b], &mut out).unwrap();
    for i in 0..out.len() {
        // Under the knee the clip is the identity: exactly the headroom's sum.
        assert_eq!(out[i], (a[i] + b[i]) * 0.5);
    }
    assert_eq!(m.bent, 0);
    assert!(m.peak < 0.25);
    // None, or one, stream.
    let mut out = vec![1.0; 8];
    Mixer::default().mix(&[], &mut out).unwrap();
    assert_eq!(out, [0.0; 8]);
    let one = [0.5f32; 8];
    Mixer::new(1.0).unwrap().mix(&[&one], &mut out).unwrap();
    assert_eq!(out, one);
}

#[test]
fn headroom_is_a_fixed_gain_so_a_stream_does_not_change_when_another_starts() {
    let a = [0.4f32; 16];
    let silent = [0.0f32; 16];
    let (mut x, mut y) = ([0.0; 16], [0.0; 16]);
    let m = Mixer::new(0.25).unwrap();
    m.mix(&[&a], &mut x).unwrap();
    m.mix(&[&a, &silent, &silent], &mut y).unwrap();
    assert_eq!(x, y);
    assert_eq!(x[0], 0.1);
}

#[test]
fn the_soft_clip_is_the_identity_then_smooth_monotonic_and_bounded() {
    let mut prev = soft_clip(-100.0);
    let mut x = -100.0f32;
    while x < 100.0 {
        let y = soft_clip(x);
        assert!(y.abs() < 1.0, "{x} -> {y}");
        assert!(y >= prev, "not monotonic at {x}");
        if x.abs() <= KNEE {
            assert_eq!(y, x);
        }
        prev = y;
        x += 0.001;
    }
    // Odd, and continuous in value and slope at the knee.
    assert_eq!(soft_clip(-2.0), -soft_clip(2.0));
    let e = 1e-3;
    let below = (soft_clip(KNEE) - soft_clip(KNEE - e)) / e;
    let above = (soft_clip(KNEE + e) - soft_clip(KNEE)) / e;
    assert!(
        (below - 1.0).abs() < 1e-3 && (above - 1.0).abs() < 1e-2,
        "{below} {above}"
    );
    // Wild values stay inside.
    for v in [
        f32::MAX,
        f32::MIN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        1e30,
        -1e30,
    ] {
        let y = soft_clip(v);
        assert!(y.abs() < 1.0 && y.is_finite(), "{v} -> {y}");
    }
    assert_eq!(soft_clip(f32::NAN), 0.0);
}

#[test]
fn many_loud_streams_never_pass_full_scale() {
    let loud = vec![1.0f32; 64];
    let streams: Vec<&[f32]> = (0..MAX_STREAMS).map(|_| &loud[..]).collect();
    let mut out = vec![0.0; 64];
    let m = Mixer::new(1.0).unwrap().mix(&streams, &mut out).unwrap();
    assert!(out.iter().all(|v| *v < 1.0 && *v > KNEE));
    assert_eq!(m.bent, 64);
    assert_eq!(m.peak, 16.0);
}

#[test]
fn a_gain_ramp_is_monotonic_with_no_step_over_epsilon() {
    let ramp = 480;
    let eps = 1.0 / ramp as f32 * 1.001;
    let mut v = Volume::new(2, 0.0, ramp).unwrap();
    v.set_gain(1.0).unwrap();
    let mut buf = vec![1.0f32; 2 * 1_000];
    v.apply(&mut buf).unwrap();
    let g: Vec<f32> = buf.iter().step_by(2).copied().collect();
    // Both channels of a frame have the same gain.
    assert!(buf.chunks(2).all(|f| f[0] == f[1]));
    assert!(g.windows(2).all(|w| w[1] >= w[0] && w[1] - w[0] <= eps));
    assert!(g[0] > 0.0 && g[0] <= eps);
    assert_eq!(g[ramp as usize - 1], 1.0);
    assert!(g[ramp as usize..].iter().all(|x| *x == 1.0));
    // Down to a half, in calls of any size: the same samples, none out of line.
    let mut w = Volume::new(1, 1.0, ramp).unwrap();
    w.set_gain(0.5).unwrap();
    let mut whole = vec![1.0f32; 1_000];
    w.apply(&mut whole).unwrap();
    let mut piecewise = vec![1.0f32; 1_000];
    let mut x = Volume::new(1, 1.0, ramp).unwrap();
    x.set_gain(0.5).unwrap();
    let mut at = 0;
    for len in [1, 2, 3, 100, 7, 387, 500] {
        x.apply(&mut piecewise[at..(at + len).min(1_000)]).unwrap();
        at += len;
        if at >= 1_000 {
            break;
        }
    }
    assert_eq!(whole, piecewise);
    assert!(
        whole
            .windows(2)
            .all(|p| p[1] <= p[0] && p[0] - p[1] <= 0.5 / ramp as f32 * 1.001)
    );
    assert_eq!(whole[999], 0.5);
}

#[test]
fn mute_ramps_to_zero_and_back_to_the_level_and_a_change_mid_ramp_does_not_jump() {
    let ramp = 300;
    let mut v = Volume::new(1, 0.8, ramp).unwrap();
    let mut buf = vec![1.0f32; 700];
    v.set_muted(true);
    v.apply(&mut buf).unwrap();
    assert!(buf.windows(2).all(|w| w[1] <= w[0]));
    assert_eq!(buf[ramp as usize - 1], 0.0);
    assert_eq!(buf[699], 0.0);
    // The level changes while muted: nothing is heard, unmute goes to the new one.
    v.set_gain(0.6).unwrap();
    assert!(v.muted());
    let mut quiet = vec![1.0f32; 50];
    v.apply(&mut quiet).unwrap();
    assert!(quiet.iter().all(|x| *x == 0.0));
    v.set_muted(false);
    let mut up = vec![1.0f32; 500];
    v.apply(&mut up).unwrap();
    assert!(up.windows(2).all(|w| w[1] >= w[0]));
    assert_eq!(up[499], 0.6);
    // Turn round half way up: the next sample is within one step of the last.
    let mut v = Volume::new(1, 0.0, ramp).unwrap();
    v.set_gain(1.0).unwrap();
    let mut a = vec![1.0f32; 100];
    v.apply(&mut a).unwrap();
    v.set_gain(0.0).unwrap();
    let mut b = vec![1.0f32; 500];
    v.apply(&mut b).unwrap();
    let step = 1.0 / ramp as f32 * 1.001;
    assert!((b[0] - a[99]).abs() <= step, "{} {}", b[0], a[99]);
    assert!(b.windows(2).all(|w| w[1] <= w[0] && w[0] - w[1] <= step));
    assert_eq!(b[499], 0.0);
}

#[test]
fn gains_clamp_and_decibels_convert() {
    let mut v = Volume::new(1, 100.0, 0).unwrap();
    assert_eq!(v.current(), MAX_GAIN);
    v.set_gain(-3.0).unwrap();
    assert_eq!(v.target(), 0.0);
    // A ramp of 0 is held to the shortest allowed.
    let mut buf = vec![1.0f32; MIN_RAMP as usize + 1];
    v.apply(&mut buf).unwrap();
    assert_eq!(buf[MIN_RAMP as usize - 1], 0.0);
    assert!((db_to_gain(-6.0).unwrap() - 0.501_187).abs() < 1e-5);
    assert_eq!(db_to_gain(0.0).unwrap(), 1.0);
    assert_eq!(db_to_gain(f32::NEG_INFINITY).unwrap(), 0.0);
    // +inf is not a gain, as `set_gain(+inf)` is not: both are NotFinite.
    assert_eq!(db_to_gain(f32::INFINITY), Err(kaimix::Error::NotFinite));
    assert_eq!(db_to_gain(60.0).unwrap(), MAX_GAIN);
    // Gains too small to be audible are 0, so no product is subnormal.
    assert_eq!(db_to_gain(-800.0).unwrap(), 0.0);
    assert_eq!(db_to_gain(-700.0).unwrap(), 0.0);
    assert!(db_to_gain(-120.0).unwrap() > 0.0);
    let mut w = Volume::new(1, 1.0e-35, 256).unwrap();
    assert_eq!(w.current(), 0.0);
    w.set_gain(1.0e-31).unwrap();
    assert_eq!(w.target(), 0.0);
    assert_eq!(Mixer::new(1.0e-35).unwrap().headroom(), 0.0);
    let mut s = [1.0e-30f32; 4];
    Volume::new(1, 1.0e-20, 256).unwrap().apply(&mut s).unwrap();
    assert!(s.iter().all(|v| *v == 0.0 || v.is_normal()));
    // The shortest ramp is MIN_RAMP frames, 5 ms at 48 kHz, not a click.
}
