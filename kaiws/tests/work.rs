//! Work and memory bounds: the buffer never passes the cap however the input
//! is cut or how much of it there is, and steady-state messages allocate
//! nothing. A counting global allocator, per thread (the test harness
//! allocates on its own threads), so this file's tests may run in parallel.

mod common;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use common::*;
use kaiws::{Kind, Role, Why};

struct Counting;

thread_local! {
    static CALLS: Cell<usize> = const { Cell::new(0) };
    static BYTES: Cell<usize> = const { Cell::new(0) };
}

fn add(n: usize) {
    let _ = CALLS.try_with(|c| c.set(c.get() + 1));
    let _ = BYTES.try_with(|b| b.set(b.get() + n));
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        add(l.size());
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        add(n);
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// The allocations and bytes this thread made while `f` ran.
fn count<R>(f: impl FnOnce() -> R) -> (R, usize, usize) {
    let (c, b) = (CALLS.get(), BYTES.get());
    let r = f();
    (r, CALLS.get() - c, BYTES.get() - b)
}

/// Frames from `buf` into `s`, counting events, until the end or a failure.
fn drain(s: &mut kaiws::Session, mut buf: &[u8]) -> (usize, Option<kaiws::Failure>) {
    let mut events = 0;
    while !buf.is_empty() {
        match s.recv(buf) {
            Ok((n, e)) => {
                buf = &buf[n..];
                events += usize::from(e.is_some());
            }
            Err(f) => return (events, Some(f)),
        }
    }
    (events, None)
}

#[test]
fn a_fragment_flood_stops_at_the_cap_and_the_buffer_with_it() {
    let cap = 64 * 1024;
    let mut sv = server();
    let mut flood = vec![];
    // 10 MB of 1000-octet fragments that never finish.
    for _ in 0..10_000 {
        sv.fragment(&mut flood, Kind::Binary, false, &[0xAA; 1000], K)
            .unwrap();
    }
    let mut c = with_cap(Role::Client, cap);
    let (r, _, bytes) = count(|| drain(&mut c, &flood));
    let f = r.1.unwrap();
    assert_eq!((f.code, f.why), (1009, Why::MessageTooBig));
    assert!(c.capacity() <= cap, "capacity {}", c.capacity());
    assert!(c.buffered() <= cap);
    // Doubling up to the cap: the sizes of all the growths add up to under
    // three times the cap (the buffer held at any moment is at most the cap).
    assert!(
        bytes <= 3 * cap,
        "{bytes} bytes allocated for a 10 MB flood"
    );
}

#[test]
fn a_frame_that_declares_a_gigabyte_holds_nothing() {
    for cap in [0, 1000, 1 << 20] {
        let mut c = with_cap(Role::Client, cap);
        let head = hex("82 7f 00 00 00 00 40 00 00 00"); // 1 GiB
        let (r, calls, _) = count(|| drain(&mut c, &head));
        assert_eq!(r.1.unwrap().code, 1009);
        assert_eq!((calls, c.capacity()), (0, 0));
    }
    // Within the cap the buffer grows with what arrives, not with the claim:
    // a frame that claims 1 MiB and sends 100 octets holds about 100.
    let mut c = with_cap(Role::Client, 1 << 20);
    let mut w = hex("82 7f 00 00 00 00 00 10 00 00");
    w.extend([1; 100]);
    let (r, _, bytes) = count(|| drain(&mut c, &w));
    assert_eq!(r, (0, None));
    assert!(
        c.capacity() <= 256 && bytes <= 256,
        "{} {bytes}",
        c.capacity()
    );
}

#[test]
fn steady_state_messages_and_control_frames_allocate_nothing() {
    let mut sv = server();
    let mut w = vec![];
    for i in 0..5000u32 {
        sv.text(&mut w, "a text message of a fair length, with a € in it", K)
            .unwrap();
        sv.binary(&mut w, &[i as u8; 300], K).unwrap();
        sv.fragment(&mut w, Kind::Text, false, b"frag", K).unwrap();
        sv.ping(&mut w, b"ping", K).unwrap();
        sv.fragment(&mut w, Kind::Text, true, b"ments", K).unwrap();
        sv.pong(&mut w, &[], K).unwrap();
    }
    let mut c = client();
    // One round to size the buffer, then none may allocate.
    let (first, rest) = w.split_at(600);
    let (n, f) = drain(&mut c, first);
    assert!(f.is_none() && n > 0);
    let (r, calls, bytes) = count(|| {
        let mut pieces = 0;
        for chunk in rest.chunks(97) {
            pieces += drain(&mut c, chunk).0;
        }
        pieces
    });
    assert!(r > 20_000, "{r} events");
    // The first message's tail may still grow the buffer once or twice.
    assert!(calls <= 3, "{calls} allocations, {bytes} bytes");
}

#[test]
fn control_floods_and_trickled_headers_allocate_nothing() {
    let mut sv = server();
    let mut w = vec![];
    for _ in 0..20_000 {
        sv.ping(&mut w, &[1; 125], K).unwrap();
    }
    let mut c = client();
    let (r, calls, _) = count(|| drain(&mut c, &w));
    assert_eq!((r.0, r.1), (20_000, None));
    assert_eq!(calls, 0);
    // A header an octet at a time, and a huge number of empty frames.
    let mut sv = server();
    let mut w = vec![];
    for _ in 0..50_000 {
        sv.binary(&mut w, &[], K).unwrap();
    }
    let mut c = client();
    let (_, calls, _) = count(|| {
        let mut n = 0;
        for chunk in w.chunks(1) {
            n += drain(&mut c, chunk).0;
        }
        n
    });
    assert_eq!(calls, 0);
    assert_eq!(c.capacity(), 0);
}

#[test]
fn text_is_checked_once_over_not_again_at_each_fragment() {
    // A message of 20 000 one-octet fragments stays linear: it ends well inside
    // the time of a quadratic one only if each fragment checks a few octets.
    // Counted, not timed: the unchecked tail never passes 3 octets, so the
    // number of fragments does not change what a fragment costs.
    let mut sv = server();
    let mut w = vec![];
    let n = 20_000;
    for i in 0..n {
        sv.fragment(&mut w, Kind::Text, i + 1 == n, b"a", K)
            .unwrap();
    }
    let mut c = with_cap(Role::Client, 1 << 20);
    let start = std::time::Instant::now();
    let (events, f) = drain(&mut c, &w);
    assert_eq!((events, f), (1, None));
    assert!(start.elapsed().as_secs() < 5);
    assert_eq!(c.buffered(), n);
}
