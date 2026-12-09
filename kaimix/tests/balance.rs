//! The balance control: the pan law, the ramp, the channel counts, and the
//! hostile cases (out-of-range positions, a change mid-ramp, a 1-frame buffer,
//! 8 channels, NaN and infinity).

use kaimix::balance::*;
use kaimix::resample::MAX_CHANNELS;
use kaimix::volume::{MIN_RAMP, Volume};
use kaimix::{Error, SAMPLE_LIMIT};

const LAW: PanLaw = PanLaw::ConstantPower;

fn run(b: &mut Balance, l: f32, r: f32, frames: usize) -> Vec<f32> {
    let mut buf: Vec<f32> = (0..frames).flat_map(|_| [l, r]).collect();
    b.apply(&mut buf).unwrap();
    buf
}

#[test]
fn size_is_what_the_docs_say() {
    assert_eq!(std::mem::size_of::<Balance>(), 48);
}

#[test]
fn the_ends_and_the_centre() {
    let (l, r) = Balance::new(2, -100, LAW, 256).unwrap().current();
    assert_eq!((l, r), (1.0, 0.0));
    let (l, r) = Balance::new(2, 100, LAW, 256).unwrap().current();
    assert_eq!((l, r), (0.0, 1.0));
    let (l, r) = Balance::new(2, 0, LAW, 256).unwrap().current();
    assert!(
        (l - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6
            && (r - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6
    );
    // -3 dB at the centre.
    assert!((20.0 * l.log10() + 3.01).abs() < 0.01);
}

/// Gains from the angle map, worked out here with cos and sin and not by the
/// crate's own law: position p is the angle (p + 100) / 200 * pi/2.
fn angle(p: i32) -> f64 {
    (p + 100) as f64 / 200.0 * std::f64::consts::FRAC_PI_2
}

#[test]
fn the_curve_between_the_ends_and_the_centre() {
    let near = |a: f32, b: f64| (a as f64 - b).abs() < 1e-6;
    for (p, l, r) in [(-50, 0.9238795, 0.3826834), (50, 0.3826834, 0.9238795)] {
        let (gl, gr) = Balance::new(2, p, LAW, 256).unwrap().current();
        assert!(near(gl, l) && near(gr, r), "{p}: {gl} {gr}");
        assert!(near(gl, angle(p).cos()) && near(gr, angle(p).sin()), "{p}");
    }
    // UnityCentre: sqrt 2 times the far side, the near side held at 1.
    let s2 = std::f64::consts::SQRT_2;
    for (p, far) in [(50, 0.5412), (1, 0.99212)] {
        let (l, r) = Balance::new(2, p, PanLaw::UnityCentre, 256)
            .unwrap()
            .current();
        assert!(near(l, s2 * angle(p).cos()) && (l as f64 - far).abs() < 1e-4);
        assert!(r >= 0.99999, "{p}: {r}");
        let (l, r) = Balance::new(2, -p, PanLaw::UnityCentre, 256)
            .unwrap()
            .current();
        assert!(near(r, s2 * angle(-p).sin()) && (r as f64 - far).abs() < 1e-4);
        assert!(l >= 0.99999, "{p}: {l}");
    }
}

#[test]
fn constant_power_at_every_position() {
    for p in -100..=100 {
        let (l, r) = Balance::new(2, p, LAW, 256).unwrap().current();
        assert!((l * l + r * r - 1.0).abs() < 1e-6, "{p}");
        assert!((0.0..=1.0).contains(&l) && (0.0..=1.0).contains(&r), "{p}");
    }
}

#[test]
fn the_pan_is_monotonic_and_mirrored() {
    let mut last = (2.0, -1.0);
    for p in -100..=100 {
        let g = Balance::new(2, p, LAW, 256).unwrap().current();
        assert!(g.0 < last.0);
        assert!(g.1 > last.1);
        last = g;
        let m = Balance::new(2, -p, LAW, 256).unwrap().current();
        assert!((m.0 - g.1).abs() < 1e-6 && (m.1 - g.0).abs() < 1e-6, "{p}");
    }
}

#[test]
fn unity_centre_is_0_db_and_never_above_1() {
    let (l, r) = Balance::new(2, 0, PanLaw::UnityCentre, 256)
        .unwrap()
        .current();
    assert!((l - 1.0).abs() < 1e-6 && (r - 1.0).abs() < 1e-6);
    let mut b = Balance::new(2, 0, PanLaw::UnityCentre, 256).unwrap();
    assert_eq!(run(&mut b, 0.5, -0.25, 1), [0.5, -0.25]);
    for p in -100..=100 {
        let (l, r) = Balance::new(2, p, PanLaw::UnityCentre, 256)
            .unwrap()
            .current();
        assert!(l <= 1.0 && r <= 1.0 && l >= 0.0 && r >= 0.0, "{p}");
        // The nearer side stays at unity.
        if p <= -50 {
            assert_eq!(l, 1.0, "{p}");
        }
        if p >= 50 {
            assert_eq!(r, 1.0, "{p}");
        }
    }
    let (l, r) = Balance::new(2, 100, PanLaw::UnityCentre, 256)
        .unwrap()
        .current();
    assert_eq!((l, r), (0.0, 1.0));
}

#[test]
fn positions_out_of_range_are_clamped() {
    for (given, held) in [(-101, -100), (101, 100), (i32::MIN, -100), (i32::MAX, 100)] {
        let a = Balance::new(2, given, LAW, 256).unwrap();
        let b = Balance::new(2, held, LAW, 256).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.position(), held);
        let mut c = Balance::new(2, 0, LAW, 256).unwrap();
        c.set_position(given);
        assert_eq!(c.position(), held);
        assert_eq!(c.target(), b.current());
    }
}

#[test]
fn a_change_ramps_in_a_straight_line_and_lands_exactly() {
    let mut b = Balance::new(2, -100, LAW, 480).unwrap();
    b.set_position(100);
    let out = run(&mut b, 1.0, 1.0, 480);
    // Left falls 1 -> 0, right rises 0 -> 1, evenly, last frame exact.
    for (i, f) in out.chunks(2).enumerate() {
        let t = (i + 1) as f32 / 480.0;
        assert!((f[0] - (1.0 - t)).abs() < 1e-5, "{i}");
        assert!((f[1] - t).abs() < 1e-5, "{i}");
    }
    assert_eq!(out[958], 0.0);
    assert_eq!(out[959], 1.0);
    assert_eq!(b.current(), b.target());
    // The largest step between two frames is one frame of the ramp: no click.
    let big = out
        .windows(3)
        .step_by(1)
        .map(|w| (w[2] - w[0]).abs())
        .fold(0.0f32, f32::max);
    assert!(big <= 2.0 / 480.0 + 1e-5, "{big}");
}

#[test]
fn a_change_mid_ramp_starts_from_where_the_gains_are() {
    let mut b = Balance::new(2, -100, LAW, 512).unwrap();
    b.set_position(100);
    run(&mut b, 1.0, 1.0, 100);
    let here = b.current();
    b.set_position(0);
    assert_eq!(b.current(), here);
    // The first frame after is within one step of where it was, no jump.
    let first = run(&mut b, 1.0, 1.0, 1);
    assert!(
        (first[0] - here.0).abs() < 2.0 / 512.0,
        "{first:?} {here:?}"
    );
    assert!((first[1] - here.1).abs() < 2.0 / 512.0);
    run(&mut b, 1.0, 1.0, 600);
    assert_eq!(b.current(), b.target());
    assert_eq!(b.current(), Balance::new(2, 0, LAW, 256).unwrap().current());
    // A change to where it already is does not start a ramp.
    let mut c = Balance::new(2, 30, LAW, 512).unwrap();
    c.set_position(30);
    let g = c.current();
    run(&mut c, 1.0, 1.0, 10);
    assert_eq!(c.current(), g);
}

#[test]
fn the_ramp_is_at_least_the_volumes_minimum() {
    let mut b = Balance::new(2, -100, LAW, 1).unwrap();
    b.set_position(100);
    run(&mut b, 1.0, 1.0, MIN_RAMP as usize - 1);
    assert_ne!(b.current(), b.target());
    run(&mut b, 1.0, 1.0, 1);
    assert_eq!(b.current(), b.target());
}

#[test]
fn on_top_of_the_volume_and_its_ramp() {
    let mut v = Volume::new(2, 1.0, 256).unwrap();
    let mut b = Balance::new(2, -100, LAW, 256).unwrap();
    v.set_gain(0.5).unwrap();
    b.set_position(100);
    let mut buf = vec![1.0f32; 2 * 256];
    v.apply(&mut buf).unwrap();
    b.apply(&mut buf).unwrap();
    // Per frame the product of the two ramps; the end is 0.5 right, 0 left.
    for (i, f) in buf.chunks(2).enumerate() {
        let t = (i + 1) as f32 / 256.0;
        assert!((f[0] - (1.0 - 0.5 * t) * (1.0 - t)).abs() < 1e-5, "{i}");
        assert!((f[1] - (1.0 - 0.5 * t) * t).abs() < 1e-5, "{i}");
    }
    assert_eq!(&buf[510..], &[0.0, 0.5]);
}

#[test]
fn one_frame_buffers_advance_the_ramp_the_same() {
    let mut a = Balance::new(2, -100, LAW, 300).unwrap();
    let mut b = a;
    a.set_position(100);
    b.set_position(100);
    let whole = run(&mut a, 1.0, 1.0, 300);
    let mut parts = Vec::new();
    for _ in 0..300 {
        parts.extend(run(&mut b, 1.0, 1.0, 1));
    }
    assert_eq!(whole, parts);
    // An empty buffer is fine and changes nothing.
    let before = a;
    a.apply(&mut []).unwrap();
    assert_eq!(a, before);
}

#[test]
fn mono_passes_at_unity() {
    let mut b = Balance::new(1, 100, LAW, 256).unwrap();
    b.set_position(-100);
    let mut buf = [0.3f32, -0.7, f32::NAN, 2.0];
    b.apply(&mut buf).unwrap();
    assert_eq!(buf, [0.3, -0.7, 0.0, 2.0]);
}

#[test]
fn eight_channels_balance_the_front_pair_only() {
    let mut b = Balance::new(8, 100, LAW, 256).unwrap();
    let mut buf: Vec<f32> = (0..8).map(|i| 0.1 * (i + 1) as f32).collect();
    let orig = buf.clone();
    b.apply(&mut buf).unwrap();
    assert_eq!(buf[0], 0.0);
    assert_eq!(buf[1], orig[1]);
    assert_eq!(&buf[2..], &orig[2..]);
    // Three channels and the maximum work; one past it does not.
    assert!(Balance::new(3, 0, LAW, 256).is_ok());
    assert!(Balance::new(MAX_CHANNELS, 0, LAW, 256).is_ok());
    assert_eq!(
        Balance::new(MAX_CHANNELS + 1, 0, LAW, 256),
        Err(Error::Channels)
    );
    assert_eq!(Balance::new(0, 0, LAW, 256), Err(Error::Channels));
    // Ramps run the same on the other channels' frames.
    let mut c = Balance::new(8, -100, LAW, 256).unwrap();
    c.set_position(100);
    let mut buf = vec![1.0f32; 8 * 256];
    c.apply(&mut buf).unwrap();
    assert_eq!(c.current(), c.target());
    assert!(buf.chunks(8).all(|f| f[2..].iter().all(|s| *s == 1.0)));
}

#[test]
fn non_finite_and_huge_samples_are_read_as_the_crate_does() {
    let mut b = Balance::new(2, 0, PanLaw::UnityCentre, 256).unwrap();
    let mut buf = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        1.0e30,
        f32::MIN_POSITIVE / 2.0,
        -1.0e30,
    ];
    b.apply(&mut buf).unwrap();
    assert_eq!(buf, [0.0, 0.0, 0.0, SAMPLE_LIMIT, 0.0, -SAMPLE_LIMIT]);
    assert!(buf.iter().all(|s| s.is_finite()));
    // Through a ramp, with a gain that gets tiny, nothing is subnormal.
    let mut c = Balance::new(2, -100, LAW, 256).unwrap();
    c.set_position(100);
    let mut buf = vec![f32::NAN; 2 * 300];
    buf[0] = f32::MIN_POSITIVE;
    buf[1] = f32::INFINITY;
    c.apply(&mut buf).unwrap();
    assert!(
        buf.iter()
            .all(|s| s.is_finite() && (*s == 0.0 || s.is_normal()))
    );
}

#[test]
fn a_huge_sample_is_clamped_before_the_gain() {
    // 1e30 is held to the limit first, then scaled: 1e6 x 0.7071, not a
    // product of 1e30 x 0.7071 that is clamped after.
    let mut b = Balance::new(2, 0, LAW, 256).unwrap();
    let mut buf = [1.0e30f32, -1.0e30];
    b.apply(&mut buf).unwrap();
    let want = SAMPLE_LIMIT as f64 * std::f64::consts::FRAC_1_SQRT_2;
    assert!((buf[0] as f64 - want).abs() < 1.0, "{}", buf[0]);
    assert!((buf[1] as f64 + want).abs() < 1.0, "{}", buf[1]);
    assert!(buf[0] < SAMPLE_LIMIT * 0.71 && buf[0] > SAMPLE_LIMIT * 0.70);
}

#[test]
fn a_product_that_is_subnormal_is_flushed_to_zero() {
    // 1e-37 is normal; at position 99 the left gain is cos(0.995 pi/2), about
    // 0.00785, so the product (7.8e-40) is subnormal and must come out 0.
    assert!(1.0e-37f32.is_normal());
    let g = angle(99).cos();
    assert!(1.0e-37 * g < f32::MIN_POSITIVE as f64 && g > 0.0);
    let mut b = Balance::new(2, 99, LAW, 256).unwrap();
    let mut buf = [1.0e-37f32, 1.0e-37, -1.0e-37, -1.0e-37];
    b.apply(&mut buf).unwrap();
    // The right gain is near 1, so its product stays normal.
    assert_eq!(buf[0].to_bits(), 0.0f32.to_bits());
    assert_eq!(buf[2].to_bits(), 0.0f32.to_bits());
    assert!(buf[1].is_normal() && buf[3].is_normal());
}

#[test]
fn a_buffer_that_is_not_whole_frames_is_refused_untouched() {
    let mut b = Balance::new(2, 50, LAW, 256).unwrap();
    let mut buf = [1.0f32, 1.0, 1.0];
    assert_eq!(b.apply(&mut buf), Err(Error::Misaligned));
    assert_eq!(buf, [1.0; 3]);
    let mut b = Balance::new(8, 50, LAW, 256).unwrap();
    assert_eq!(b.apply(&mut [1.0; 9]), Err(Error::Misaligned));
}
