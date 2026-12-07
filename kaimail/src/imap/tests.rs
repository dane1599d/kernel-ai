//! Work counted, not timed: how many bytes the IMAP framer looks at and how
//! many the input buffer moves. A test that read a clock would pass on a
//! machine that is fast enough for the old quadratic code, and fail on a slow one
//! for no fault of the code.

use super::*;

fn client() -> Imap {
    let mut cfg = Config::new(true);
    cfg.max_response = 64 * 1024 * 1024;
    let mut c = Imap::new(cfg);
    c.feed(b"* OK hi\r\n").unwrap();
    c
}

#[test]
fn a_response_fed_a_byte_at_a_time_is_scanned_once() {
    // A line just under the ceiling, a byte at a time.
    let mut c = client();
    let before = c.framer.examined;
    let mut wire = b"* FLAGS (".to_vec();
    wire.extend(core::iter::repeat_n(b'a', 10_000));
    for b in &wire {
        c.feed(&[*b]).unwrap();
    }
    assert!(
        c.framer.examined - before <= 2 * wire.len(),
        "{} bytes examined for {} fed",
        c.framer.examined - before,
        wire.len()
    );
    // A long response of short lines, 16 bytes at a time.
    let mut c = client();
    let before = c.framer.examined;
    let mut wire = b"* 1 FETCH (".to_vec();
    for _ in 0..20_000 {
        wire.extend_from_slice(b"A {0}\r\n");
    }
    for piece in wire.chunks(16) {
        c.feed(piece).unwrap();
    }
    assert!(c.framer.examined - before <= 2 * wire.len());
    // And a literal waited for: its bytes are not examined at all until they are in.
    let mut c = client();
    let before = c.framer.examined;
    c.feed(b"* LIST () NIL {1000000}\r\n").unwrap();
    for _ in 0..1000 {
        c.feed(&[b'x'; 1000]).unwrap();
    }
    assert!(
        c.framer.examined - before <= 100,
        "{}",
        c.framer.examined - before
    );
}

#[test]
fn compaction_moves_only_what_is_left_over() {
    // Sixty thousand whole responses in one read: nothing is left to move.
    let mut c = client();
    let mut wire = Vec::new();
    for i in 0..60_000 {
        wire.extend_from_slice(alloc::format!("* {i} EXISTS\r\n").as_bytes());
    }
    c.feed(&wire).unwrap();
    assert_eq!(c.moved, 0);
    assert!(c.framer.examined <= 2 * wire.len() + 64);
    // With half a response at the end: that half, once.
    let mut c = client();
    let mut wire2 = wire.clone();
    wire2.extend_from_slice(b"* 7 EXI");
    c.feed(&wire2).unwrap();
    assert!(c.moved <= 7, "{}", c.moved);
    // Half a response with nothing after it: nothing to move.
    let mut c = client();
    c.feed(b"* FLAGS (aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        .unwrap();
    assert_eq!(c.moved, 0);
}
