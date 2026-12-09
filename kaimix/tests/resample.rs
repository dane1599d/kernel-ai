//! The resampler against ideal signals: a sweep, images and aliases, the
//! passband, joins between calls, exact lengths.

mod common;
use common::*;
use kaimix::resample::{MAX_CHANNELS, Resampler};

fn rms(x: &[f64]) -> f64 {
    (x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64).sqrt()
}

#[test]
fn a_sweep_through_44100_to_48000_matches_the_ideal_chirp() {
    let k = kernel();
    let (f0, f1, dur, a) = (100.0, 17_000.0, 2.0, 0.5);
    let n_in = (44_100.0 * dur) as usize;
    let x: Vec<f32> = (0..n_in)
        .map(|i| (a * chirp_phase(f0, f1, dur, i as f64 / 44_100.0).sin()) as f32)
        .collect();
    let y = run(&k, 44_100, 48_000, 1, &x);
    assert_eq!(y.len(), 96_000);
    // The chirp stops dead at 17 kHz; the 64 frames at each end hold the filter's
    // answer to that cut, which the ideal chirp does not have.
    let err: Vec<f64> = y
        .iter()
        .enumerate()
        .skip(64)
        .take(y.len() - 128)
        .map(|(m, v)| *v as f64 - a * chirp_phase(f0, f1, dur, m as f64 / 48_000.0).sin())
        .collect();
    let rel = db(rms(&err) / (a / 2f64.sqrt()));
    println!("sweep error {rel:.1} dB");
    assert!(rel < -85.0, "{rel}");
    // The worst single sample is under -70 dB of full scale, too.
    let worst = err.iter().fold(0.0f64, |m, e| m.max(e.abs()));
    assert!(db(worst) < -70.0, "{}", db(worst));
}

#[test]
fn the_image_of_a_tone_is_rejected() {
    // 10 kHz at 44.1 kHz: its image at 34.1 kHz folds to 13.9 kHz at 48 kHz.
    let k = kernel();
    let x = sine(44_100, 10_000.0, 0.5, 0.0, 0, 44_100);
    let y = run(&k, 44_100, 48_000, 1, &x);
    let mid = &y[4_800..y.len() - 4_800];
    let tone = amplitude_at(mid, 48_000, 10_000.0);
    let image = amplitude_at(mid, 48_000, 13_900.0);
    println!("image {:.1} dB", db(image / tone));
    assert!((tone - 0.5).abs() < 1e-4, "{tone}");
    assert!(db(image / tone) < -95.0, "{}", db(image / tone));
}

#[test]
fn a_tone_above_the_new_nyquist_is_rejected_not_aliased() {
    // 48 -> 44.1 kHz: 22.6 kHz would fold to 21.5 kHz, 23 kHz to 21.1 kHz.
    let k = kernel();
    for (f, alias) in [(22_600.0, 21_500.0), (23_000.0, 21_100.0)] {
        let x = sine(48_000, f, 0.5, 0.0, 0, 48_000);
        let y = run(&k, 48_000, 44_100, 1, &x);
        let mid = &y[4_410..y.len() - 4_410];
        let got = amplitude_at(mid, 44_100, alias);
        println!("{f} Hz: alias {:.1} dB", db(got / 0.5));
        assert!(db(got / 0.5) < -80.0, "{f}: {}", db(got / 0.5));
    }
}

#[test]
fn the_passband_is_flat_to_0_84_of_nyquist() {
    let k = kernel();
    for (rin, rout) in [(44_100, 48_000), (48_000, 44_100), (22_050, 48_000)] {
        let nyq = rin.min(rout) as f64 / 2.0;
        for frac in [0.05, 0.3, 0.6, 0.84] {
            let f = nyq * frac;
            let x = sine(rin, f, 0.5, 0.3, 0, rin as usize);
            let y = run(&k, rin, rout, 1, &x);
            let mid = &y[rout as usize / 10..y.len() - rout as usize / 10];
            let g = db(amplitude_at(mid, rout, f) / 0.5);
            assert!(g.abs() < 0.01, "{rin}->{rout} at {frac}: {g} dB");
        }
    }
}

#[test]
fn a_constant_stays_constant() {
    let k = kernel();
    for (rin, rout) in [
        (44_100, 48_000),
        (48_000, 44_100),
        (8_000, 48_000),
        (96_000, 8_000),
    ] {
        let x = vec![0.25f32; rin as usize / 4];
        let y = run(&k, rin, rout, 1, &x);
        let edge = 40 * (rout as usize).max(rin as usize) / (rout as usize).min(rin as usize);
        for v in &y[edge..y.len() - edge] {
            assert!((v - 0.25).abs() < 1e-6, "{rin}->{rout}: {v}");
        }
    }
}

#[test]
fn the_length_is_exact_and_the_ratio_does_not_drift() {
    let k = kernel();
    for (rin, rout, n) in [
        (44_100u32, 48_000u32, 441_000usize),
        (48_000, 44_100, 480_000),
        (22_050, 48_000, 22_050),
        (8_000, 48_000, 1),
        (8_000, 48_000, 0),
        (96_000, 8_000, 12_345),
        (44_100, 48_000, 7),
    ] {
        let y = run(&k, rin, rout, 1, &vec![0.1; n]);
        let want = (n as u64 * rout as u64).div_ceil(rin as u64) as usize;
        assert_eq!(y.len(), want, "{rin}->{rout} of {n}");
    }
    // After 100 s of 44.1 kHz in one stream the 160/147 position is still exact.
    let mut r = Resampler::new(&k, 44_100, 48_000, 1).unwrap();
    let block = vec![0.0f32; 44_100];
    let mut out = vec![0.0f32; 48_100];
    let mut total = 0usize;
    for _ in 0..100 {
        let p = r.process(&block, &mut out).unwrap();
        assert_eq!(p.read, block.len());
        total += p.written;
    }
    let (w, done) = r.flush(&mut out).unwrap();
    assert!(done);
    assert_eq!(total + w, 100 * 48_000);
}

#[test]
fn an_arbitrary_ratio_works() {
    let k = kernel();
    let ratio = 0.9;
    let mut r = Resampler::with_ratio(&k, ratio, 1).unwrap();
    let x = sine(48_000, 1_000.0, 0.5, 0.0, 0, 24_000);
    let mut out = vec![0.0; r.max_output(x.len()) + 4];
    let p = r.process(&x, &mut out).unwrap();
    let (w, _) = r.flush(&mut out[p.written..]).unwrap();
    // Output m is the input at m * ratio; its frequency in the new clock is 1000 / ratio.
    let n = p.written + w;
    assert!((n as f64 - 24_000.0 / ratio).abs() <= 1.0, "{n}");
    let want = sine(48_000, 1_000.0, 0.5, 0.0, 0, 1).len();
    assert_eq!(want, 1);
    for (m, v) in out[100..n - 100].iter().enumerate() {
        let t = (m + 100) as f64 * ratio / 48_000.0;
        let ideal = 0.5 * (2.0 * std::f64::consts::PI * 1_000.0 * t).sin();
        assert!((*v as f64 - ideal).abs() < 2e-3, "{m}: {v} {ideal}");
    }
}

#[test]
fn calls_split_anywhere_give_the_same_samples_and_the_phase_is_continuous() {
    let k = kernel();
    let x = sine(44_100, 1_000.0, 0.5, 0.0, 0, 44_100);
    let whole = run(&k, 44_100, 48_000, 1, &x);
    // The same signal, in uneven pieces, into a small output buffer.
    let mut r = Resampler::new(&k, 44_100, 48_000, 1).unwrap();
    let mut got = Vec::new();
    let mut out = [0.0f32; 7];
    let mut pos = 0;
    let mut chunk = 1;
    while pos < x.len() {
        let end = (pos + chunk).min(x.len());
        let mut piece = &x[pos..end];
        while !piece.is_empty() {
            let p = r.process(piece, &mut out).unwrap();
            got.extend_from_slice(&out[..p.written]);
            piece = &piece[p.read..];
        }
        pos = end;
        chunk = chunk * 3 % 997 + 1;
    }
    loop {
        let (w, done) = r.flush(&mut out).unwrap();
        got.extend_from_slice(&out[..w]);
        if done {
            break;
        }
    }
    assert_eq!(got, whole);
    // And, around the join of two halves, no worse than anywhere else.
    let mut r = Resampler::new(&k, 44_100, 48_000, 1).unwrap();
    let mut y = vec![0.0f32; 60_000];
    let half = x.len() / 2;
    let a = r.process(&x[..half], &mut y).unwrap();
    let b = r.process(&x[half..], &mut y[a.written..]).unwrap();
    let n = a.written + b.written;
    let worst = |lo: usize, hi: usize| {
        (lo..hi)
            .map(|m| {
                let ideal =
                    0.5 * (2.0 * std::f64::consts::PI * 1_000.0 * m as f64 / 48_000.0).sin();
                (y[m] as f64 - ideal).abs()
            })
            .fold(0.0, f64::max)
    };
    let at_join = worst(a.written - 40, a.written + 40);
    let elsewhere = worst(100, a.written - 40).max(worst(a.written + 40, n - 100));
    println!("join {at_join:e}, elsewhere {elsewhere:e}");
    assert!(at_join <= elsewhere * 1.05, "{at_join} {elsewhere}");
    assert!(elsewhere < 2e-5, "{elsewhere}");
}

#[test]
fn channels_do_not_mix_and_every_count_works() {
    let k = kernel();
    for ch in 1..=MAX_CHANNELS {
        let n = 2_000;
        let mut x = vec![0.0f32; n * ch];
        for (c, tone) in (0..ch).zip((1..).map(|i| 300.0 * i as f64)) {
            for (i, s) in sine(44_100, tone, 0.4, 0.0, 0, n).iter().enumerate() {
                x[i * ch + c] = *s;
            }
        }
        let y = run(&k, 44_100, 48_000, ch, &x);
        for c in 0..ch {
            let lane: Vec<f32> = y.iter().skip(c).step_by(ch).copied().collect();
            let one = run(
                &k,
                44_100,
                48_000,
                1,
                &x.iter().skip(c).step_by(ch).copied().collect::<Vec<_>>(),
            );
            assert_eq!(lane, one, "{ch} channels, lane {c}");
        }
    }
}

#[test]
fn taps_follow_the_ratio() {
    let k = kernel();
    let taps = |a, b| Resampler::new(&k, a, b, 2).unwrap().taps();
    assert_eq!(taps(44_100, 48_000), 64);
    assert_eq!(taps(8_000, 48_000), 64);
    assert_eq!(taps(48_000, 44_100), 70);
    assert_eq!(taps(96_000, 48_000), 128);
    assert_eq!(taps(16_000, 1_000), 1024);
}

#[test]
fn equal_rates_are_a_bit_exact_copy() {
    let k = kernel();
    for rate in [44_100u32, 48_000, 96_000] {
        for ch in [1usize, 2, 8] {
            let x: Vec<f32> = (0..ch * 777)
                .map(|i| ((i * 7919) % 2001) as f32 / 1000.0 - 1.0)
                .collect();
            let y = run(&k, rate, rate, ch, &x);
            assert_eq!(y, x, "{rate} {ch}");
            let mut r = Resampler::new(&k, rate, rate, ch).unwrap();
            assert_eq!(r.taps(), 0);
            // In small pieces and a small output buffer: the same samples, and
            // what does not fit stays unread.
            let mut got = Vec::new();
            let mut out = vec![0.0f32; 5 * ch];
            let mut at = 0;
            while at < x.len() {
                let p = r.process(&x[at..], &mut out).unwrap();
                assert_eq!(p.read, p.written);
                assert!(p.read <= 5);
                got.extend_from_slice(&out[..p.written * ch]);
                at += p.read * ch;
            }
            assert_eq!(got, x);
            assert_eq!(r.flush(&mut out).unwrap(), (0, true));
        }
    }
    // A ratio of 1 any other way is the same.
    let r = Resampler::with_ratio(&k, 1.0, 2).unwrap();
    assert_eq!(r.taps(), 0);
    // The passband that the filter would have cost is intact: 21 kHz at 48.
    let x = sine(48_000, 21_000.0, 0.5, 0.0, 0, 4_800);
    assert_eq!(run(&k, 48_000, 48_000, 1, &x), x);
}
