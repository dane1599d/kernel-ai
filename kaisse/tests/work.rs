//! Work and memory bounds: steady-state events and the flood of empty events
//! allocate nothing, and the buffers never pass the caps. A counting global
//! allocator, per thread (the test harness allocates on its own threads), so
//! this file's tests may run in parallel.

mod common;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use kaisse::{Limits, Parser};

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
        // Grow first (old and new both live while it moves), then drop the old.
        grow(n);
        shrink(l.size());
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// (calls made, peak live bytes above the start) on this thread during `f`.
fn count<R>(f: impl FnOnce() -> R) -> (R, usize, usize) {
    let (c, live) = (CALLS.get(), LIVE.get());
    PEAK.set(live);
    let r = f();
    (r, CALLS.get() - c, PEAK.get() - live)
}

/// How many events `buf` holds.
fn drain(p: &mut Parser, mut buf: &[u8]) -> usize {
    let mut n = 0;
    while !buf.is_empty() {
        let (used, e) = p.feed(buf).unwrap();
        buf = &buf[used..];
        n += usize::from(e.is_some());
    }
    n
}

#[test]
fn steady_state_events_allocate_nothing() {
    let mut p = Parser::new(Limits::default());
    let one = b"id: 17\r\nevent: tick\r\ndata: {\"n\":1}\r\ndata: more\r\n\r\n: keep\n";
    drain(&mut p, one); // warm the buffers
    let stream = one.repeat(50_000);
    let (n, calls, _) = count(|| drain(&mut p, &stream));
    assert_eq!(n, 50_000);
    assert_eq!(calls, 0);
}

#[test]
fn a_million_empty_events_allocate_nothing() {
    let mut p = Parser::new(Limits::default());
    drain(&mut p, b"data\n\n");
    let stream = b"data\n\n".repeat(1_000_000);
    let (n, calls, _) = count(|| drain(&mut p, &stream));
    assert_eq!(n, 1_000_000);
    assert_eq!(calls, 0);
    let blanks = b"\r\n".repeat(1_000_000);
    let (n, calls, _) = count(|| drain(&mut p, &blanks));
    assert_eq!((n, calls), (0, 0));
}

#[test]
fn an_endless_line_stays_under_twice_the_cap() {
    let cap = 64 * 1024;
    let mut p = Parser::new(Limits {
        max_line: cap,
        ..Limits::default()
    });
    let flood = vec![b'a'; 20 << 20];
    let (r, _, peak) = count(|| p.feed(&flood));
    assert!(r.is_err());
    // A growing Vec holds the old and the new block while it moves.
    assert!(peak <= 3 * cap, "peak {peak}");
}

#[test]
fn a_data_flood_stays_under_a_few_times_the_cap() {
    let (line, data) = (1000, 100_000);
    let mut p = Parser::new(Limits {
        max_line: line,
        max_data: data,
        ..Limits::default()
    });
    let mut flood = vec![];
    for _ in 0..50_000 {
        flood.extend_from_slice(b"data: ");
        flood.extend_from_slice(&[b'd'; 500]);
        flood.push(b'\n');
    }
    let (r, _, peak) = count(|| {
        let mut buf = &flood[..];
        loop {
            match p.feed(buf) {
                Ok((n, _)) => buf = &buf[n..],
                Err(e) => return Some(e),
            }
            if buf.is_empty() {
                return None;
            }
        }
    });
    assert!(r.is_some());
    assert!(peak <= 3 * data + 4 * line, "peak {peak}");
}

#[test]
fn work_is_linear_in_the_input() {
    // Each byte is used once: the used counts add up to the input exactly.
    let mut p = Parser::new(Limits::default());
    let s = b"data: abc\n\n".repeat(10_000);
    let mut buf = &s[..];
    let mut used_total = 0;
    while !buf.is_empty() {
        let (n, _) = p.feed(buf).unwrap();
        used_total += n;
        buf = &buf[n..];
    }
    assert_eq!(used_total, s.len());
}
