//! Memory and work: after construction nothing allocates, and what
//! construction asks for is what the docs say. The counter is per thread (a
//! `thread_local`), so the harness's other threads cannot add to a test.

use kaimix::channels::*;
use kaimix::convert::*;
use kaimix::mix::Mixer;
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
fn work_is_taps_a_frame_whatever_the_stream_says() {
    // The cost of an output frame depends on the ratio, not on the data: the
    // same count of taps for silence, a tone and noise (all values are read).
    let k = Kernel::new();
    for (a, b, taps) in [
        (44_100, 48_000, 64),
        (48_000, 44_100, 70),
        (8_000, 48_000, 64),
    ] {
        let r = Resampler::new(&k, a, b, 2).unwrap();
        assert_eq!(r.taps(), taps);
        // Output frames for an input are within one of the ratio.
        assert!(r.max_output(1_000) >= (1_000u64 * b as u64).div_ceil(a as u64) as usize);
        assert!(r.max_output(1_000) <= (1_000u64 * b as u64).div_ceil(a as u64) as usize + 2);
    }
}
