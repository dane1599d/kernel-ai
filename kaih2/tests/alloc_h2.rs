//! Allocation by the frame layer and the connection: the steady-state frames
//! allocate nothing, and hostile input allocates within the caps. A counting
//! global allocator, so this file has one test.

mod h2common;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use h2common::*;
use kaih2::frame;
use kaih2::{Config, Connection, Event, Failure, Role};

struct Counting;
static CALLS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        CALLS.fetch_add(1, Relaxed);
        BYTES.fetch_add(l.size(), Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        CALLS.fetch_add(1, Relaxed);
        BYTES.fetch_add(n, Relaxed);
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

fn count<R>(f: impl FnOnce() -> R) -> (R, usize, usize) {
    let (c, b) = (CALLS.load(Relaxed), BYTES.load(Relaxed));
    let r = f();
    (r, CALLS.load(Relaxed) - c, BYTES.load(Relaxed) - b)
}

/// Whole frames from `buf` into `c`, until the end or a connection error.
fn run(c: &mut Connection, mut buf: &[u8]) -> Option<Failure> {
    while let Some((f, n)) = frame::decode(buf, c.max_recv_frame()).unwrap() {
        buf = &buf[n..];
        if let Err(e) = c.recv(&f)
            && e.is_connection()
        {
            return Some(e);
        }
    }
    None
}

#[test]
fn frames_allocate_nothing_and_floods_allocate_within_the_caps() {
    let mut s = server();
    feed(&mut s, &headers(1, false, true, b"\x82")).unwrap();

    // DATA, WINDOW_UPDATE, PING, PRIORITY and a SETTINGS that moves one window:
    // no allocation, however many.
    let mut v = vec![];
    for i in 0..5000u32 {
        frame::write_data(&mut v, 1, &[0; 4], false, Some(2));
        frame::write_window_update(&mut v, 0, 100);
        frame::write_window_update(&mut v, 1, 100);
        frame::write_ping(&mut v, [0; 8], false);
        frame::write_priority(
            &mut v,
            1,
            frame::Priority {
                dependency: 3,
                exclusive: false,
                weight: 1,
            },
        );
        if i % 1000 == 0 {
            frame::write_settings(&mut v, &[(4, 65_535 + i)]);
        }
        // Keep the receive window open (the caller's grants are not frames).
    }
    let (r, calls, bytes) = count(|| {
        let mut taken = 0;
        let mut buf = &v[..];
        while let Some((f, n)) = frame::decode(buf, 16_384).unwrap() {
            buf = &buf[n..];
            if matches!(f, frame::Frame::Data { .. }) && taken % 8 == 0 {
                let _ = s.grant(0, 100);
                let _ = s.grant(1, 100);
            }
            let _ = s.recv(&f);
            taken += 1;
        }
        taken
    });
    assert!(r > 25_000);
    assert_eq!((calls, bytes), (0, 0), "{calls} allocations");

    // A CONTINUATION flood: bytes held stop at the cap, and so do the
    // allocations (one buffer, grown by doubling).
    let cfg = Config {
        max_header_block: 4096,
        max_header_frames: 100_000,
        ..Config::default()
    };
    let mut s = Connection::new(Role::Server, cfg).unwrap();
    feed(&mut s, &settings_bytes(&[])).unwrap();
    let mut flood = headers(1, false, false, &[0x82; 1000]);
    for _ in 0..10_000 {
        flood.extend_from_slice(&continuation(1, false, &[0x82; 1000]));
    }
    let (r, _, bytes) = count(|| run(&mut s, &flood));
    assert_eq!(r, Some(Failure::Connection(kaih2::Code::EnhanceYourCalm)));
    assert!(
        bytes <= 4 * 4096 + 1024,
        "{bytes} bytes for a flood of 10 MB"
    );

    // Streams over the cap are refused without a table entry, and the block
    // buffer is reused: after the first, nothing allocates.
    let local = kaih2::Settings {
        max_concurrent_streams: Some(5),
        ..defaults()
    };
    let mut s = Connection::new(
        Role::Server,
        Config {
            local,
            ..Config::default()
        },
    )
    .unwrap();
    s.initial_settings();
    feed(&mut s, &settings_bytes(&[])).unwrap();
    feed(&mut s, &ack_bytes()).unwrap();
    for i in 0..5u32 {
        feed(&mut s, &headers(2 * i + 1, false, true, &[0x82; 100])).unwrap();
    }
    feed(&mut s, &headers(11, false, true, &[0x82; 100])).unwrap(); // warm-up: refused
    let mut v = vec![];
    for i in 6..10_000u32 {
        frame::write_headers(&mut v, 2 * i + 1, &[0x82; 100], false, true, None, None);
    }
    let (_, calls, _) = count(|| {
        let mut buf = &v[..];
        let mut refused = 0;
        while let Some((f, n)) = frame::decode(buf, 16_384).unwrap() {
            buf = &buf[n..];
            if let Ok(Event::Block {
                how: kaih2::Handling::Refuse,
                ..
            }) = s.recv(&f)
            {
                refused += 1;
            }
        }
        assert_eq!(refused, 9994);
    });
    // The memory of reset streams is a set of at most twice the stream cap
    // (a tree node now and then), so under one allocation a refused stream and
    // nothing for the block, which reuses its buffer.
    assert!(
        calls < 9994 / 2,
        "{calls} allocations for 9994 refused streams"
    );
}
