//! permessage-deflate against the peer that lies: bombs, cut and garbled
//! streams, reserved bits on the wrong frames. A counting allocator, per
//! thread, shows the memory stays bounded.

mod common;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use common::*;
use kaiws::deflate::{Compressor, Params};
use kaiws::{Config, Failure, Role, Session, Why, frame};

struct Counting;

thread_local! {
    static BYTES: Cell<usize> = const { Cell::new(0) };
    static LIVE: Cell<usize> = const { Cell::new(0) };
    static PEAK: Cell<usize> = const { Cell::new(0) };
}

fn grow(n: usize) {
    let _ = BYTES.try_with(|b| b.set(b.get() + n));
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
        // Old and new are both live while it copies: grow first.
        grow(n);
        shrink(l.size());
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// The most bytes this thread held live above where it started while `f` ran.
fn peak<R>(f: impl FnOnce() -> R) -> (R, usize) {
    let start = LIVE.get();
    PEAK.set(start);
    let r = f();
    (r, PEAK.get() - start)
}

fn cfg(max_message: usize, max_ratio: usize) -> Config {
    Config {
        max_message,
        max_ratio,
    }
}

fn client(c: Config) -> Session {
    Session::with_deflate(Role::Client, c, Params::default())
}

/// A frame from a server with RSV1 set (or not).
fn frame_of(fin: bool, rsv: u8, op: u8, payload: &[u8]) -> Vec<u8> {
    let mut v = vec![];
    frame::write_rsv(&mut v, fin, rsv, op, payload, None);
    v
}

/// The wire payload of `data` as a sync-flushed message.
fn squeezed(data: &[u8]) -> Vec<u8> {
    Compressor::new(false, 15)
        .piece(data, true)
        .unwrap()
        .to_vec()
}

fn fails_with(s: &mut Session, stream: &[u8]) -> Failure {
    let (_, f) = run(s, stream, stream.len().max(1));
    f.expect("must fail")
}

#[test]
fn a_bomb_stops_at_the_cap_and_memory_with_it() {
    // 64 MiB of zeros is about 64 KiB to 1 KiB per MiB on the wire, the most
    // deflate does (about 1032 to 1).
    let zeros = vec![0u8; 64 << 20];
    let wire = squeezed(&zeros);
    drop(zeros);
    assert!(wire.len() < 100_000, "{}", wire.len());
    let stream = frame_of(true, 0b100, frame::BINARY, &wire);
    // The wire fits the compressed cap, and 64 MiB is past the output cap.
    let mut s = client(cfg(wire.len() + 1, 2000));
    let (f, bytes) = peak(|| fails_with(&mut s, &stream));
    assert_eq!((f.code, f.why), (1009, Why::MessageTooBig));
    // The compressed message and the inflated one, each within the cap, the
    // buffer's growth counted with the old and new both live, and a few KiB.
    assert!(bytes < 3 * (wire.len() + 1) + 8 * 1024, "peak {bytes}");
    // A small message that would inflate to 1 MiB and more: refused at the cap.
    let small = squeezed(&vec![0u8; 8 << 20]);
    assert!(small.len() < 16 * 1024, "{}", small.len());
    let stream = frame_of(true, 0b100, frame::BINARY, &small);
    let mut s = client(cfg(1 << 20, 100_000));
    let (f, bytes) = peak(|| fails_with(&mut s, &stream));
    assert_eq!((f.code, f.why), (1009, Why::MessageTooBig));
    // The output so far (1 MiB, grown by what is needed), the 16 KiB of wire and
    // a few KiB, not 8 MiB.
    assert!(bytes < (3 << 19) + small.len() + 8 * 1024, "peak {bytes}");
    // The ratio: 400 KiB of zeros in about 400 octets, at a ratio of 10.
    let tiny = squeezed(&vec![0u8; 400 * 1024]);
    let stream = frame_of(true, 0b100, frame::BINARY, &tiny);
    let f = fails_with(&mut client(cfg(1 << 20, 10)), &stream);
    assert_eq!((f.code, f.why), (1009, Why::InflateRatio));
    // Whole in the default limits: 1 MiB of zeros is under both.
    let one = squeezed(&vec![0u8; 1 << 20]);
    assert!(one.len() * 1100 + 4096 >= 1 << 20, "{}", one.len());
    let stream = frame_of(true, 0b100, frame::BINARY, &one);
    let (evs, f) = run(&mut client(Config::default()), &stream, 4096);
    assert!(f.is_none());
    assert!(matches!(&evs[..], [Ev::Message(_, d)] if d.len() == 1 << 20));
}

#[test]
fn a_kilobyte_of_wire_cannot_reach_a_gigabyte() {
    // About 1 KiB on the wire inflates to about 1 MiB at the very most; the
    // 1 GiB the same wire would need is not a deflate stream. Fed as 1 KiB
    // that claims to be one, whatever comes out stops at the caps.
    let wire = squeezed(&vec![0u8; 1 << 20]);
    assert!(wire.len() < 2048, "{}", wire.len());
    for _ in 0..3 {
        // The same message many times, with context takeover: each one is its
        // own message under the caps, and none builds on another's size.
        let mut s = client(Config::default());
        let stream = frame_of(true, 0b100, frame::BINARY, &wire);
        for _ in 0..4 {
            let (evs, f) = run(&mut s, &stream, 1500);
            assert!(f.is_none(), "{f:?}");
            assert_eq!(evs.len(), 1);
        }
    }
    // Under a smaller cap the same wire is refused, with a bounded buffer.
    let stream = frame_of(true, 0b100, frame::BINARY, &wire);
    let mut s = client(cfg(64 * 1024, 100_000));
    let (f, bytes) = peak(|| fails_with(&mut s, &stream));
    assert_eq!((f.code, f.why), (1009, Why::MessageTooBig));
    assert!(bytes < 96 * 1024 + wire.len() + 8 * 1024, "peak {bytes}");
}

#[test]
fn a_cut_or_garbled_stream_is_refused() {
    let text: String = (0..400)
        .map(|i| format!("line {i} of the text; "))
        .collect();
    let wire = squeezed(text.as_bytes());
    let mut refused = 0;
    for cut in 0..wire.len() {
        let stream = frame_of(true, 0b100, frame::TEXT, &wire[..cut]);
        let (evs, f) = run(&mut client(Config::default()), &stream, 64);
        match (evs.as_slice(), f) {
            // Never the whole text.
            ([Ev::Message(_, d)], None) => assert_ne!(d, text.as_bytes(), "cut {cut}"),
            ([], Some(f)) => {
                assert!(matches!(f.why, Why::BadDeflate | Why::BadUtf8), "{f:?}");
                refused += 1;
            }
            other => panic!("cut {cut}: {other:?}"),
        }
    }
    // Nearly all of them, and the one a message that is cut in two plain
    // pieces of a stored block is.
    assert!(refused > wire.len() * 9 / 10, "{refused} of {}", wire.len());
    // Bit flips: an error, or a message that is not the text; never a panic.
    let mut seed = 99u32;
    for i in 0..2000 {
        let mut w = wire.clone();
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        let at = (seed >> 8) as usize % w.len();
        w[at] ^= 1 << (seed % 8);
        let stream = frame_of(true, 0b100, frame::BINARY, &w);
        let (_, _) = run(&mut client(Config::default()), &stream, 97);
        let _ = i;
    }
    // Plain garbage.
    for g in [&b"\xff\xff\xff\xff"[..], b"\x07", b"\x00\x00", b"\xfd\xfe"] {
        let stream = frame_of(true, 0b100, frame::BINARY, g);
        let f = fails_with(&mut client(Config::default()), &stream);
        assert_eq!((f.code, f.why), (1007, Why::BadDeflate), "{g:?}");
    }
    // Text that inflates to bytes that are not UTF-8: 1007 too.
    let bad = squeezed(&[b'a', 0xff, 0xfe, b'b']);
    let stream = frame_of(true, 0b100, frame::TEXT, &bad);
    let f = fails_with(&mut client(Config::default()), &stream);
    assert_eq!((f.code, f.why), (1007, Why::BadUtf8));
    // A stored block that claims more than it holds is a cut stream.
    let stream = frame_of(
        true,
        0b100,
        frame::BINARY,
        &[0x00, 0x09, 0x00, 0xf6, 0xff, 1, 2],
    );
    let f = fails_with(&mut client(Config::default()), &stream);
    assert_eq!(f.why, Why::BadDeflate);
}

#[test]
fn rsv1_only_where_it_is_agreed() {
    let wire = squeezed(b"Hello");
    let fail = |s: &mut Session, f: Vec<u8>| {
        let f = fails_with(s, &f);
        (f.code, f.why)
    };
    // On a control frame of any kind.
    for op in [frame::PING, frame::PONG, frame::CLOSE] {
        let payload: &[u8] = if op == frame::CLOSE { &[3, 232] } else { b"" };
        let mut s = client(Config::default());
        assert_eq!(
            fail(&mut s, frame_of(true, 0b100, op, payload)),
            (1002, Why::Rsv),
            "{op}"
        );
    }
    // On a continuation frame, even of a compressed message.
    let mut stream = frame_of(false, 0b100, frame::TEXT, &wire[..3]);
    stream.extend(frame_of(true, 0b100, frame::CONTINUATION, &wire[3..]));
    assert_eq!(
        fail(&mut client(Config::default()), stream),
        (1002, Why::Rsv)
    );
    // RSV2 and RSV3, alone or with RSV1.
    for rsv in [0b010, 0b001, 0b110, 0b101, 0b111] {
        let f = frame_of(true, rsv, frame::TEXT, &wire);
        assert_eq!(
            fail(&mut client(Config::default()), f),
            (1002, Why::Rsv),
            "{rsv:03b}"
        );
    }
    // Not agreed: RSV1 on a data frame is an error as it always was.
    let f = frame_of(true, 0b100, frame::TEXT, &wire);
    assert_eq!(fail(&mut common::client(), f), (1002, Why::Rsv));
    // A message with RSV1 clear is not inflated, whatever is agreed; and a
    // compressed one after it is.
    let mut stream = frame_of(true, 0, frame::TEXT, b"plain");
    stream.extend(frame_of(true, 0b100, frame::TEXT, &wire));
    let (evs, f) = run(&mut client(Config::default()), &stream, 3);
    assert!(f.is_none());
    assert_eq!(
        evs,
        [
            Ev::Message(kaiws::Kind::Text, b"plain".to_vec()),
            Ev::Message(kaiws::Kind::Text, b"Hello".to_vec())
        ]
    );
    // A control frame between the fragments of a compressed message.
    let mut stream = frame_of(false, 0b100, frame::TEXT, &wire[..3]);
    stream.extend(frame_of(true, 0, frame::PING, b"p"));
    stream.extend(frame_of(true, 0, frame::CONTINUATION, &wire[3..]));
    let (evs, f) = run(&mut client(Config::default()), &stream, 1);
    assert!(f.is_none());
    assert_eq!(evs.len(), 2);
    assert_eq!(evs[1], Ev::Message(kaiws::Kind::Text, b"Hello".to_vec()));
}

#[test]
fn the_compressed_side_is_capped_too() {
    // A fragment flood of compressed data stops at the cap, as plain ones do.
    let mut stream = vec![];
    stream.extend(frame_of(false, 0b100, frame::BINARY, &[0u8; 1000]));
    for _ in 0..200 {
        stream.extend(frame_of(false, 0, frame::CONTINUATION, &[0u8; 1000]));
    }
    let mut s = client(cfg(32 * 1024, 1100));
    let (f, bytes) = peak(|| fails_with(&mut s, &stream));
    assert_eq!((f.code, f.why), (1009, Why::MessageTooBig));
    assert!(bytes < 48 * 1024 + 8 * 1024, "peak {bytes}");
}

#[test]
fn forgotten_history_reads_zeros_even_after_more_than_32_kib() {
    // miniz_oxide does not refuse a back-reference before the start of a stream
    // (zlib does): it reads the zero-filled window. After a reset that must be
    // all of the window, not only its first bytes: 40 KiB of history, then a
    // message that points back at it, reads as NULs and never as the history.
    let mut tx = Compressor::new(false, 15);
    let first = vec![b'Z'; 40 * 1024];
    let again = vec![b'Z'; 100];
    let w1 = tx.piece(&first, true).unwrap().to_vec();
    let w2 = tx.piece(&again, true).unwrap().to_vec();
    let mut stream = frame_of(true, 0b100, frame::BINARY, &w1);
    stream.extend(frame_of(true, 0b100, frame::BINARY, &w2));
    let bin = |d: Vec<u8>| Ev::Message(kaiws::Kind::Binary, d);
    // Kept: the second is the 100 Zs it says.
    let (evs, f) = run(&mut client(Config::default()), &stream, 4096);
    assert!(f.is_none());
    assert_eq!(evs, [bin(first.clone()), bin(again)]);
    // Forgotten after each message: 100 NULs.
    let p = Params {
        server_no_context_takeover: true,
        ..Params::default()
    };
    let mut s = Session::with_deflate(Role::Client, Config::default(), p);
    let (evs, f) = run(&mut s, &stream, 4096);
    assert!(f.is_none());
    assert_eq!(evs, [bin(first), bin(vec![0; 100])]);
}
