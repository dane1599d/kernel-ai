//! Memory and work: after construction nothing allocates, and what
//! construction asks for is what the docs say. The counter is per thread (a
//! `thread_local`), so the harness's other threads cannot add to a test.

use kaimix::balance::{Balance, PanLaw};
use kaimix::channels::*;
use kaimix::convert::*;
use kaimix::mix::{Mixer, soft_clip};
use kaimix::resample::*;
use kaimix::volume::Volume;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;
thread_local! {
    static ASKED: Cell<usize> = const { Cell::new(0) };
    static CALLS: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ASKED.with(|a| a.set(a.get() + l.size()));
        CALLS.with(|a| a.set(a.get() + 1));
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        ASKED.with(|a| a.set(a.get() + n.saturating_sub(l.size())));
        CALLS.with(|a| a.set(a.get() + 1));
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// (bytes, calls) the running thread asked for while `f` ran.
fn counted<T>(f: impl FnOnce() -> T) -> (T, usize, usize) {
    let (b, c) = (ASKED.with(Cell::get), CALLS.with(Cell::get));
    let out = f();
    (out, ASKED.with(Cell::get) - b, CALLS.with(Cell::get) - c)
}

#[test]
fn construction_asks_for_what_the_docs_say() {
    let (k, bytes, _) = counted(Kernel::new);
    // 32 KiB of table (plus the Arc's counts).
    assert!((32_772..32_900).contains(&bytes), "{bytes}");
    // Stereo 44.1 -> 48: a ring of 64 frames and 64 coefficients.
    let (_, bytes, calls) = counted(|| Resampler::new(&k, 44_100, 48_000, 2).unwrap());
    assert_eq!((bytes, calls), (64 * 2 * 4 + 64 * 4, 2));
    // The worst: 8 channels at 16:1 down.
    let (_, bytes, _) = counted(|| Resampler::new(&k, 16_000, 1_000, 8).unwrap());
    assert_eq!(bytes, 1024 * 8 * 4 + 1024 * 4);
}

#[test]
fn nothing_allocates_after_construction() {
    let k = Kernel::new();
    let mut r = Resampler::new(&k, 44_100, 48_000, 2).unwrap();
    let x = vec![0.25f32; 2 * 4_410];
    let mut y = vec![0.0f32; 2 * 4_900];
    let mut m = vec![0.0f32; 4_410];
    let mut mixed = vec![0.0f32; 4_410];
    let mut s = vec![0.0f32; 2 * 4_410];
    let mut i = vec![0i16; 2 * 4_410];
    let mut i24 = vec![0i32; 2 * 4_410];
    let mut f = vec![0.0f32; 2 * 4_410];
    let mut d = Dither::new(1);
    let mut v = Volume::new(2, 1.0, 480).unwrap();
    let ((), bytes, calls) = counted(|| {
        for _ in 0..20 {
            let p = r.process(&x, &mut y).unwrap();
            assert_eq!(p.read, 4_410);
            v.set_gain(0.5).unwrap();
            v.set_muted(false);
            v.apply(&mut y[..p.written * 2]).unwrap();
            Mixer::default().mix(&[&m, &m, &m], &mut mixed).unwrap();
            stereo_to_mono(&x, &mut m).unwrap();
            mono_to_stereo(&m, &mut s).unwrap();
            f32_to_i16(&s, &mut i, Some(&mut d)).unwrap();
            i16_to_f32(&i, &mut f).unwrap();
            f32_to_i24(&f, &mut i24).unwrap();
            i24_to_f32(&i24, &mut f).unwrap();
            i24_to_i16(&i24, &mut i, Some(&mut d)).unwrap();
        }
        let mut tail = [0.0f32; 2 * 200];
        r.flush(&mut tail).unwrap();
    });
    assert_eq!((bytes, calls), (0, 0));
}

#[test]
fn the_other_paths_allocate_nothing_either() {
    let k = Kernel::new();
    // A downsampler, a ratio given as a float, and equal rates; each driven
    // through a one-frame output (the held-input path), a flush that is not
    // done, a reset, and a flush that is.
    let mut down = Resampler::new(&k, 48_000, 44_100, 2).unwrap();
    let mut arb = Resampler::with_ratio(&k, 0.9, 1).unwrap();
    let mut same = Resampler::new(&k, 48_000, 48_000, 2).unwrap();
    let x = vec![0.3f32; 2 * 3_000];
    let mut y = vec![0.0f32; 2 * 3_300];
    let mut one = [0.0f32; 2];
    let mut f = [0.0f32; 2 * 4_000];
    let mut packed = vec![0u8; 3 * 1_000];
    packed
        .iter_mut()
        .enumerate()
        .for_each(|(i, b)| *b = i as u8);
    let mut unpacked = vec![0.0f32; 1_000];
    let mut deep = vec![0.0f32; 1_000];
    let ((), bytes, calls) = counted(|| {
        for r in [&mut down, &mut same] {
            let p = r.process(&x, &mut one).unwrap();
            assert!(p.read < 3_000 || r.taps() == 0);
            // Not done: no room.
            let (w, done) = r.flush(&mut []).unwrap();
            assert_eq!(w, 0);
            assert_eq!(done, r.taps() == 0);
            r.reset();
            let p = r.process(&x, &mut y).unwrap();
            assert_eq!(p.read, 3_000);
            r.flush(&mut f).unwrap();
            r.reset();
        }
        let p = arb.process(&x[..3_000], &mut y[..3_300]).unwrap();
        assert_eq!(p.read, 3_000);
        arb.flush(&mut f[..4_000]).unwrap();
        arb.reset();
        i24_packed_to_f32(&packed, &mut unpacked).unwrap();
        i32_to_f32(&[1, -5, 1 << 30, 1 << 20], 21, &mut deep[..4]).unwrap();
        let mut sum = 0.0;
        for i in -2_000..=2_000 {
            sum += soft_clip(i as f32 * 0.001);
        }
        assert!(sum.abs() < 1e-2);
    });
    assert_eq!((bytes, calls), (0, 0));
}

#[test]
fn equal_rates_ask_for_no_memory() {
    let k = Kernel::new();
    let (_, bytes, calls) = counted(|| Resampler::new(&k, 48_000, 48_000, 8).unwrap());
    assert_eq!((bytes, calls), (0, 0));
    let (_, bytes, _) = counted(|| Resampler::with_ratio(&k, 1.0, 2).unwrap());
    assert_eq!(bytes, 0);
}

#[test]
fn work_is_taps_a_frame_whatever_the_stream_says() {
    // The cost of an output frame depends on the ratio, not on the data: the
    // same frames out, the same taps, and the same (no) memory for silence, a
    // tone and noise.
    let k = Kernel::new();
    for (a, b, taps) in [
        (44_100u32, 48_000u32, 64),
        (48_000, 44_100, 70),
        (8_000, 48_000, 64),
        (48_000, 48_000, 0),
    ] {
        let mut r = Resampler::new(&k, a, b, 2).unwrap();
        assert_eq!(r.taps(), taps);
        let mut seed = 99u32;
        let streams: [Vec<f32>; 3] = [
            vec![0.0; 2 * 1_000],
            (0..2_000).map(|i| (i as f32 * 0.05).sin() * 0.5).collect(),
            (0..2_000)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (seed >> 8) as f32 / 8_388_608.0 - 1.0
                })
                .collect(),
        ];
        let mut counts = Vec::new();
        for x in &streams {
            r.reset();
            let mut y = vec![0.0f32; 2 * r.max_output(1_000)];
            let (res, bytes, _) = counted(|| {
                let p = r.process(x, &mut y).unwrap();
                let (w, done) = r.flush(&mut y[p.written * 2..]).unwrap();
                assert!(done);
                p.written + w
            });
            assert_eq!(bytes, 0);
            counts.push(res);
        }
        assert!(counts.iter().all(|c| *c == counts[0]), "{counts:?}");
        // Output frames for an input are within one of the ratio.
        let exact = (1_000u64 * u64::from(b)).div_ceil(u64::from(a)) as usize;
        assert_eq!(counts[0], exact);
        assert!(r.max_output(1_000) >= exact && r.max_output(1_000) <= exact + 2);
    }
}

#[test]
fn balance_never_allocates() {
    for ch in [1usize, 2, 8] {
        let (mut b, bytes, _) =
            counted(|| Balance::new(ch, -100, PanLaw::ConstantPower, 480).unwrap());
        assert_eq!(bytes, 0);
        let mut buf = vec![0.5f32; ch * 1_000];
        let (_, bytes, calls) = counted(|| {
            b.set_position(100);
            b.apply(&mut buf).unwrap();
            b.set_position(-101);
            b.apply(&mut buf[..ch]).unwrap();
            b.set_position(7);
            b.apply(&mut buf).unwrap();
        });
        assert_eq!((bytes, calls), (0, 0), "{ch} channels");
    }
}
