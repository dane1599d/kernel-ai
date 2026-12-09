//! Counts what an integration test cannot see: the bytes copied to the
//! last-event id (a copy reuses capacity, so no allocation shows it).

use core::cell::Cell;

use crate::{Limits, Parser};

std::thread_local! {
    pub(crate) static COPIED: Cell<u64> = const { Cell::new(0) };
}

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
fn blank_lines_do_not_copy_an_id_again() {
    let l = Limits {
        max_id: 1 << 24,
        ..Limits::default()
    };
    let mut p = Parser::new(l);
    // About 3 MiB decoded: each 0xFF is U+FFFD.
    let mut s = b"id: ".to_vec();
    s.extend(std::iter::repeat_n(0xFFu8, (1 << 20) - 6));
    s.push(b'\n');
    drain(&mut p, &s);
    let before = COPIED.get();
    assert_eq!(before, 0, "no dispatch yet");
    drain(&mut p, &b"\n".repeat(1_000_000));
    // Once, at the first blank line; not once per line.
    let id = p.last_event_id().unwrap().len() as u64;
    assert!(id > 3 << 19);
    assert_eq!(COPIED.get(), id);
    // Events with data and the same id still copy only when it is set again.
    drain(&mut p, &b"data: x\n\n".repeat(1000));
    assert_eq!(COPIED.get(), id);
    drain(&mut p, b"id: 2\n\n");
    assert_eq!(COPIED.get(), id + 1);
}

#[test]
fn an_id_set_to_the_same_value_copies_only_its_own_size() {
    let mut p = Parser::new(Limits::default());
    drain(&mut p, &b"id: abc\ndata: x\n\n".repeat(1000));
    assert_eq!(COPIED.get(), 3000);
}
