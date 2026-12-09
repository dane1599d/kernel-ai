//! Shared by the test files: signals and measurements.
#![allow(dead_code)]

use kaimix::resample::{Kernel, Resampler};
use std::f64::consts::PI;
use std::sync::Arc;

pub fn kernel() -> Arc<Kernel> {
    Kernel::new()
}

/// `n` mono frames of `a * sin(2 pi f t + p)` at `rate`.
pub fn sine(rate: u32, f: f64, a: f64, p: f64, start: usize, n: usize) -> Vec<f32> {
    (start..start + n)
        .map(|i| (a * (2.0 * PI * f * i as f64 / rate as f64 + p).sin()) as f32)
        .collect()
}

/// A linear chirp's phase at time `t`, `f0` to `f1` Hz over `dur` seconds.
pub fn chirp_phase(f0: f64, f1: f64, dur: f64, t: f64) -> f64 {
    2.0 * PI * (f0 * t + (f1 - f0) * t * t / (2.0 * dur))
}

/// The amplitude of `x`'s component at `f` Hz (Goertzel, Hann-windowed so a
/// tone's leakage does not hide what is being looked for).
pub fn amplitude_at(x: &[f32], rate: u32, f: f64) -> f64 {
    let n = x.len();
    let (mut re, mut im, mut wsum) = (0.0, 0.0, 0.0);
    for (i, s) in x.iter().enumerate() {
        let w = 0.5 - 0.5 * (2.0 * PI * i as f64 / (n - 1) as f64).cos();
        let ph = 2.0 * PI * f * i as f64 / rate as f64;
        re += *s as f64 * w * ph.cos();
        im -= *s as f64 * w * ph.sin();
        wsum += w;
    }
    2.0 * (re * re + im * im).sqrt() / wsum
}

pub fn db(ratio: f64) -> f64 {
    20.0 * ratio.max(1e-30).log10()
}

/// All of `input` through a fresh resampler, flushed, in one call each.
pub fn run(k: &Arc<Kernel>, rin: u32, rout: u32, ch: usize, input: &[f32]) -> Vec<f32> {
    let mut r = Resampler::new(k, rin, rout, ch).unwrap();
    let mut out = vec![0.0; (r.max_output(input.len() / ch) + 8) * ch];
    let p = r.process(input, &mut out).unwrap();
    assert_eq!(p.read, input.len() / ch);
    let (w, done) = r.flush(&mut out[p.written * ch..]).unwrap();
    assert!(done);
    out.truncate((p.written + w) * ch);
    out
}
