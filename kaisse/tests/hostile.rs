//! A hostile server: ceilings, endless lines, numbers that do not fit, bytes
//! that are not UTF-8, floods of empty events, and every cut of a CR.

mod common;
use common::*;
use kaisse::{Error, Limits, Parser};

fn small() -> Limits {
    Limits {
        max_line: 16,
        max_data: 20,
        ..Limits::default()
    }
}

#[test]
fn a_line_at_the_cap_is_read_and_one_byte_more_is_not() {
    let mut p = Parser::new(small());
    // "data: " is 6 bytes; 10 more make 16.
    let (e, err) = run(&mut p, b"data: 0123456789\n\n", 3);
    assert_eq!((e, err), (vec![ev("message", "0123456789", "")], None));
    let mut p = Parser::new(small());
    assert_eq!(
        run(&mut p, b"data: 0123456789X\n\n", 3),
        (vec![], Some(Error::LineTooLong))
    );
    // With CRLF the CR is not part of the line.
    let mut p = Parser::new(small());
    assert_eq!(run(&mut p, b"data: 0123456789\r\n\r\n", 1).0.len(), 1);
}

#[test]
fn an_endless_line_stops_at_the_cap_whatever_it_is() {
    for line in [&b"data: "[..], b":", b"x", b"retry: ", b"\xFF"] {
        let mut p = Parser::new(small());
        let mut stream = line.to_vec();
        stream.extend(std::iter::repeat_n(b'a', 1 << 20));
        let (e, err) = run(&mut p, &stream, 4096);
        assert_eq!((e.len(), err), (0, Some(Error::LineTooLong)), "{line:?}");
    }
}

#[test]
fn the_error_sticks_until_a_reset() {
    let mut p = Parser::new(small());
    assert_eq!(p.feed(&[b'a'; 17]).err(), Some(Error::LineTooLong));
    assert_eq!(p.feed(b"data: x\n\n").err(), Some(Error::LineTooLong));
    assert_eq!(p.feed(b"").err(), Some(Error::LineTooLong));
    p.reset();
    assert_eq!(run(&mut p, b"data: x\n\n", 9).0, [ev("message", "x", "")]);
}

#[test]
fn the_data_of_an_event_is_capped_with_its_joining_lfs() {
    // 19 bytes dispatched: "123456789\n123456789"; the cap is 20.
    let mut p = Parser::new(small());
    let ok = b"data: 123456789\ndata: 123456789\n\n";
    assert_eq!(
        run(&mut p, ok, 5).0,
        [ev("message", "123456789\n123456789", "")]
    );
    let mut p = Parser::new(small());
    let bad = b"data: 1234567890\ndata: 1234567890\n\n";
    assert_eq!(run(&mut p, bad, 5), (vec![], Some(Error::DataTooLong)));
    // Exactly the cap is read, one more is not.
    let mut p = Parser::new(small());
    let at = [
        b"data: ".as_slice(),
        &[b'x'; 10],
        b"\ndata: ",
        &[b'y'; 9],
        b"\n\n",
    ]
    .concat();
    assert_eq!(run(&mut p, &at, 4).0[0].1.len(), 20);
    let mut p = Parser::new(small());
    let over = [
        b"data: ".as_slice(),
        &[b'x'; 10],
        b"\ndata: ",
        &[b'y'; 10],
        b"\n\n",
    ]
    .concat();
    assert_eq!(run(&mut p, &over, 4).1, Some(Error::DataTooLong));
    // Many tiny lines add up too.
    let mut p = Parser::new(small());
    let many = b"data\n".repeat(100);
    assert_eq!(run(&mut p, &many, 7), (vec![], Some(Error::DataTooLong)));
    // The cap is per event: the buffer is empty again after a dispatch.
    let mut p = Parser::new(small());
    let two = b"data: 123456789\ndata: 123456789\n\n".repeat(3);
    assert_eq!(run(&mut p, &two, 11).0.len(), 3);
}

#[test]
fn a_flood_of_long_data_lines_ends_at_the_data_cap() {
    let l = Limits {
        max_line: 1000,
        max_data: 5000,
        ..Limits::default()
    };
    let mut p = Parser::new(l);
    let mut stream = vec![];
    for _ in 0..100_000 {
        stream.extend_from_slice(b"data: ");
        stream.extend_from_slice(&[b'z'; 900]);
        stream.push(b'\n');
    }
    let (e, err) = run(&mut p, &stream, 65536);
    assert_eq!((e.len(), err), (0, Some(Error::DataTooLong)));
}

#[test]
fn retry_with_signs_spaces_or_30_digits() {
    let t = |s: &[u8]| {
        let mut p = Parser::new(Limits::default());
        let (_, err) = run(&mut p, s, 1);
        assert_eq!(err, None);
        p.retry_ms()
    };
    for s in [
        &b"retry: -1\n"[..],
        b"retry:+1\n",
        b"retry: 1 2\n",
        b"retry:\t1\n",
        b"retry: \n",
    ] {
        assert_eq!(t(s), 3000, "{s:?}");
    }
    assert_eq!(t(b"retry: 100000000000000000000000000000\n"), 60_000);
    assert_eq!(t(b"retry: 000000000000000000000000000005\n"), 5);
    // 30 digits of 9 after a good value: the cap, not a wrap to a small one.
    assert_eq!(
        t(b"retry: 5\nretry: 999999999999999999999999999999\n"),
        60_000
    );
}

#[test]
fn an_id_over_its_cap_is_an_error() {
    let l = Limits {
        max_id: 8,
        ..Limits::default()
    };
    let mut p = Parser::new(l);
    assert_eq!(run(&mut p, b"id: 12345678\ndata: x\n\n", 3).0.len(), 1);
    let mut p = Parser::new(l);
    assert_eq!(
        run(&mut p, b"id: 123456789\ndata: x\n\n", 3),
        (vec![], Some(Error::IdTooLong))
    );
    // The cap is on the decoded bytes: three bad bytes are nine.
    let mut p = Parser::new(l);
    assert_eq!(
        run(&mut p, b"id: \xFF\xFF\xFF\n", 99).1,
        Some(Error::IdTooLong)
    );
}

#[test]
fn a_nul_in_an_id_is_refused_wherever_it_is() {
    for id in [&b"\0"[..], b"\0a", b"a\0", b"a\0b", b"\0\0\0"] {
        let mut s = b"id: keep\nid: ".to_vec();
        s.extend_from_slice(id);
        s.extend_from_slice(b"\ndata: x\n\n");
        assert_eq!(parse(&s), [ev("message", "x", "keep")], "{id:?}");
    }
}

#[test]
fn bad_utf8_in_values_and_names_never_fails_and_never_makes_a_line_end() {
    // A bad name is an unknown field; the line after it is read as usual.
    assert_eq!(parse(b"\xFFdata: x\n\xC0:\n\n"), []);
    assert_eq!(
        parse(b"\xFFdata: x\n\xC0:\ndata: y\n\n"),
        [ev("message", "y", "")]
    );
    // Every byte value in a value and in a name; the line ends only at CR/LF.
    let mut s = b"data: ".to_vec();
    s.extend((0..=255u8).filter(|b| *b != b'\r' && *b != b'\n'));
    s.extend_from_slice(b"\n\n");
    let e = parse(&s);
    assert_eq!(e.len(), 1);
    assert!(e[0].1.contains('\u{FFFD}') && e[0].1.contains('\0'));
    // Truncated sequences before every line end.
    for tail in [
        &b"\xE2"[..],
        b"\xE2\x82",
        b"\xF0\x9F\x92",
        b"\xC0",
        b"\xED\xA0\x80",
    ] {
        let mut s = b"data: ".to_vec();
        s.extend_from_slice(tail);
        s.extend_from_slice(b"\r\n\r\n");
        let e = parse(&s);
        assert_eq!(e.len(), 1, "{tail:?}");
        assert!(e[0].1.chars().all(|c| c == '\u{FFFD}'), "{tail:?}");
    }
}

#[test]
fn a_million_empty_events() {
    let mut p = Parser::new(Limits::default());
    // Blank lines dispatch nothing.
    let blanks = b"\n".repeat(1_000_000);
    assert_eq!(run(&mut p, &blanks, 65536), (vec![], None));
    // Events with a data line and no text: all of them come, one by one.
    let evs = b"data\n\n".repeat(1_000_000);
    let mut n = 0usize;
    let mut rest = &evs[..];
    while !rest.is_empty() {
        let (used, e) = p.feed(rest).unwrap();
        rest = &rest[used..];
        if let Some(e) = e {
            assert_eq!((e.event, e.data), ("message", ""));
            n += 1;
        }
    }
    assert_eq!(n, 1_000_000);
    // CR only.
    let mut p = Parser::new(Limits::default());
    let cr = b"data\r\r".repeat(1_000_000);
    assert_eq!(run(&mut p, &cr, 65536).0.len(), 1_000_000);
    // CRLF, with an id on each.
    let mut p = Parser::new(Limits::default());
    let crlf = b"id: 1\r\ndata\r\n\r\n".repeat(100_000);
    assert_eq!(run(&mut p, &crlf, 65536).0.len(), 100_000);
}

#[test]
fn a_cr_at_the_end_of_a_chunk_in_every_place() {
    // Each cut of this stream gives the same events.
    let s = b"data:a\r\ndata:b\r\r\ndata:c\n\r\n\r";
    let want = parse(s);
    assert_eq!(want, [ev("message", "a\nb", ""), ev("message", "c", "")]);
    for chunk in 1..=s.len() {
        let mut p = Parser::new(Limits::default());
        assert_eq!(run(&mut p, s, chunk), (want.clone(), None), "chunk {chunk}");
    }
    // A CR alone as a chunk, then an LF alone: one line end, not two.
    let mut p = Parser::new(Limits::default());
    assert_eq!(p.feed(b"data:a").unwrap(), (6, None));
    assert_eq!(p.feed(b"\r").unwrap(), (1, None));
    // The LF is the second half of that line end: no blank line, no event.
    assert_eq!(p.feed(b"\n").unwrap(), (1, None));
    // This CR is the blank line.
    let (n, e) = p.feed(b"\r").unwrap();
    assert_eq!((n, e.map(|e| e.data)), (1, Some("a")));
    assert_eq!(p.feed(b"\n").unwrap(), (1, None));
    assert_eq!(p.comments(), 0);
}

#[test]
fn the_next_stream_after_a_failure_starts_clean() {
    let mut p = Parser::new(small());
    run(
        &mut p,
        b"id: 5\ndata: a\n\nid: 6\ndata: 1234567890123456789012345\n",
        4,
    );
    p.reset();
    assert_eq!(p.last_event_id(), Some("5"));
    assert_eq!(run(&mut p, b"data: b\n\n", 3).0, [ev("message", "b", "5")]);
}

#[test]
fn feed_always_makes_progress_or_returns_an_event() {
    // Random-looking input from a fixed generator, read in odd cuts: used
    // bytes are never 0 for a non-empty input, and never past its end.
    let mut x: u32 = 0x1234_5678;
    let mut bytes = vec![];
    for _ in 0..200_000 {
        x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let alphabet = b"\r\n:data: eventidretry0\xEF\xBB\xBF\xFF";
        bytes.push(alphabet[(x >> 24) as usize % alphabet.len()]);
    }
    for chunk in [1usize, 2, 3, 7, 4096] {
        let mut p = Parser::new(Limits {
            max_line: 64,
            max_data: 256,
            ..Limits::default()
        });
        let mut rest = &bytes[..];
        'all: while !rest.is_empty() {
            let end = chunk.min(rest.len());
            match p.feed(&rest[..end]) {
                Ok((n, _)) => {
                    assert!(n > 0 && n <= end);
                    rest = &rest[n..];
                }
                Err(_) => {
                    p.reset();
                    rest = &rest[end..];
                    continue 'all;
                }
            }
        }
    }
}
