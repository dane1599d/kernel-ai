//! Work and memory bounds, with a counting global allocator per thread (the
//! test harness allocates on its own threads, so these tests may run in
//! parallel): verifying holds one chunk and the plan, a lying length makes
//! nothing, and reading a file back allocates nothing once the buffer is warm.

mod common;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use common::*;
use kaibackup::{Encoder, Limits, verify};

struct Counting;

thread_local! {
    static CALLS: Cell<usize> = const { Cell::new(0) };
    static LIVE: Cell<usize> = const { Cell::new(0) };
    static PEAK: Cell<usize> = const { Cell::new(0) };
}

fn grow(n: usize) {
    let _ = CALLS.try_with(|c| c.set(c.get() + 1));
    let _ = LIVE.try_with(|l| {
        l.set(l.get() + n);
        let _ = PEAK.try_with(|p| p.set(p.get().max(l.get())));
    });
}

fn shrink(n: usize) {
    let _ = LIVE.try_with(|l| l.set(l.get().saturating_sub(n)));
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        grow(l.size());
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        shrink(l.size());
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        // Grow first (old and new are both live while it moves).
        grow(n);
        shrink(l.size());
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// (result, calls, peak live bytes above the start) on this thread.
fn count<R>(f: impl FnOnce() -> R) -> (R, usize, usize) {
    let (c, live) = (CALLS.get(), LIVE.get());
    PEAK.set(live);
    let r = f();
    (r, CALLS.get() - c, PEAK.get() - live)
}

#[test]
fn verifying_a_big_file_holds_one_chunk() {
    let l = Limits {
        max_chunk: 64 << 10,
        ..lim()
    };
    let mut out = Vec::with_capacity(9 << 20);
    let mut e = Encoder::new(l, |b| out.extend_from_slice(b));
    e.file("big", 0o644, 0, 8 << 20).unwrap();
    let block = vec![0xA5; 1 << 20];
    for _ in 0..8 {
        e.data(&block).unwrap();
    }
    e.finish().unwrap();
    let (p, _, peak) = count(|| verify(&out[..], &l).unwrap());
    assert_eq!(p.total, 8 << 20);
    // The chunk buffer, a path and the plan: nowhere near the file.
    assert!(peak <= 4 * (64 << 10), "peak {peak}");
}

#[test]
fn a_lying_chunk_length_or_size_makes_nothing() {
    let mut r = Raw::new();
    r.file("f", 1 << 40);
    r.b.extend_from_slice(&(1u32 << 20).to_le_bytes());
    let s = r.end();
    let (e, _, peak) = count(|| verify(&s[..], &lim()).unwrap_err());
    assert_eq!(e, kaibackup::Error::Truncated);
    assert!(peak < 1 << 14, "peak {peak}");
}

#[test]
fn a_flood_of_entries_stops_at_the_cap_with_bounded_memory() {
    let l = Limits {
        max_entries: 10_000,
        ..lim()
    };
    let mut r = Raw::new();
    for i in 0..50_000 {
        r.dir(&format!("d{i}"));
    }
    let s = r.end();
    let (e, _, peak) = count(|| verify(&s[..], &l).unwrap_err());
    assert_eq!(e, kaibackup::Error::TooManyEntries);
    // 10 000 entries of well under 200 bytes each, in the plan and the tree.
    assert!(peak <= 10_000 * 400, "peak {peak}");
}

#[test]
fn reading_a_file_back_allocates_nothing_when_the_buffer_is_warm() {
    let l = Limits {
        max_chunk: 4096,
        ..lim()
    };
    let mut out = vec![];
    let mut e = Encoder::new(l, |b| out.extend_from_slice(b));
    e.file("f", 0o644, 0, 1 << 20).unwrap();
    e.data(&vec![7u8; 1 << 20]).unwrap();
    e.finish().unwrap();
    let p = verify(&out[..], &l).unwrap();
    let mut buf = Vec::with_capacity(4096);
    let (n, calls, _) = count(|| {
        let mut n = 0;
        p.read_file(&out[..], &p.entries[0], &mut buf, |c| -> Result<(), ()> {
            n += c.len();
            Ok(())
        })
        .unwrap();
        n
    });
    assert_eq!((n, calls), (1 << 20, 0));
}

#[test]
fn the_writer_allocates_only_for_its_tree() {
    let mut out = Vec::with_capacity(1 << 20);
    let mut e = Encoder::new(lim(), |b| out.extend_from_slice(b));
    e.file("f", 0o644, 0, 400_000).unwrap();
    let block = vec![1u8; 100_000];
    let (_, calls, peak) = count(|| {
        for _ in 0..4 {
            e.data(&block).unwrap();
        }
    });
    assert_eq!((calls, peak), (0, 0));
}
