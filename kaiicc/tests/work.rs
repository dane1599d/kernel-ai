//! Work follows the ceilings, not what the file says: a counting allocator
//! totals every byte the running thread asks for. It counts per thread, so
//! the harness's own output thread cannot add to a test's total.

mod common;
use common::*;
use kaiicc::{Ceiling, Error, Limits, Profile};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::time::Instant;

struct Counting;
thread_local! {
    static ASKED: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ASKED.with(|a| a.set(a.get() + l.size()));
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        ASKED.with(|a| a.set(a.get() + n.saturating_sub(l.size())));
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

fn counted<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let before = ASKED.with(Cell::get);
    let out = f();
    (out, ASKED.with(Cell::get) - before)
}

/// A profile of the six matrix tags and `fill` filler tags of `each` bytes
/// (a `curv` that claims what it holds), so it is as big as asked.
fn fat(fill: usize, each: usize) -> Vec<u8> {
    let mut tags = rgb_tags(&SRGB, &srgb_trc());
    let entries = (each - 12) / 2;
    for i in 0..fill {
        let sig = [
            b'x',
            b'0' + (i / 100) as u8,
            b'0' + (i / 10 % 10) as u8,
            b'0' + (i % 10) as u8,
        ];
        tags.push((sig, curv_lying(entries as u32, entries)));
    }
    build(&Hdr::default(), &tags)
}

#[test]
fn a_big_profile_costs_what_the_tags_cost() {
    // 8 MB, 254 tags.
    let p = fat(248, 32768);
    assert!(p.len() > 8_000_000, "{}", p.len());
    let start = Instant::now();
    let (t, asked) = counted(|| Profile::parse(&p, &limits()).unwrap().to_srgb().unwrap());
    assert!(start.elapsed().as_secs() < 10);
    // The tag list and two sorts of it; the transform itself is on the stack.
    assert!(asked < 64 << 10, "{asked}");
    assert!(near(t.pixel([30, 60, 90]), [30, 60, 90], 1));
}

#[test]
fn a_long_curve_costs_no_more_than_a_short_one() {
    // The lookup is 256 reads however many entries the table has, so the
    // 65,536-entry one asks for exactly what a 2-entry one does.
    let tab: Vec<u16> = (0..65536u32).map(|i| (i % 65536) as u16).collect();
    let long = rgb_profile(&SRGB, &curv_table(&tab));
    let short = rgb_profile(&SRGB, &curv_table(&[0, 65535]));
    let build_one = |p: &[u8]| Profile::parse(p, &limits()).unwrap().to_srgb().unwrap();
    let (_, a_long) = counted(|| build_one(&long));
    let (_, a_short) = counted(|| build_one(&short));
    assert_eq!(a_long, a_short);
    assert!(a_long < 16 << 10, "{a_long}");
}

#[test]
fn a_ceiling_is_hit_before_anything_is_allocated() {
    let good = srgb_like();
    let mut count = good.clone();
    count[128..132].copy_from_slice(&u32::MAX.to_be_bytes());
    let mut short = good.clone();
    short[128..132].copy_from_slice(&200u32.to_be_bytes());
    let mut size = good.clone();
    size[..4].copy_from_slice(&u32::MAX.to_be_bytes());
    let small = Limits {
        max_input: 100,
        ..limits()
    };
    let (r, asked) = counted(|| {
        (
            Profile::parse(&count, &limits()).unwrap_err(),
            Profile::parse(&short, &limits()).unwrap_err(),
            Profile::parse(&size, &limits()).unwrap_err(),
            Profile::parse(&good, &small).unwrap_err(),
            Profile::parse(&good[..100], &limits()).unwrap_err(),
        )
    });
    assert_eq!(
        r,
        (
            Error::TooBig(Ceiling::Tags),
            Error::Truncated,
            Error::Truncated,
            Error::TooBig(Ceiling::Input),
            Error::Truncated,
        )
    );
    assert_eq!(asked, 0);
    // A curve past the cap, read from a profile that parsed: nothing more.
    let p = rgb_profile(&SRGB, &curv_lying(u32::MAX, 0));
    let prof = Profile::parse(&p, &limits()).unwrap();
    let (e, asked) = counted(|| prof.to_srgb().unwrap_err());
    assert_eq!(e, Error::TooBig(Ceiling::Curve));
    assert_eq!(asked, 0);
}

#[test]
fn applying_allocates_nothing() {
    let t = Profile::parse(&p3_like(), &limits())
        .unwrap()
        .to_srgb()
        .unwrap();
    // 4 million pixels.
    let mut buf: Vec<u8> = (0..16usize << 20)
        .map(|i| (i * 7 + i / 255) as u8)
        .collect();
    let start = Instant::now();
    let (r, asked) = counted(|| t.apply(&mut buf));
    r.unwrap();
    assert_eq!(asked, 0);
    assert!(start.elapsed().as_secs() < 20);
    // Alpha was not touched.
    for (i, a) in buf.iter().skip(3).step_by(4).enumerate().take(1000) {
        assert_eq!(*a, ((4 * i + 3) * 7 + (4 * i + 3) / 255) as u8);
    }
}
