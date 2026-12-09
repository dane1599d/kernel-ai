//! The standard's rules, with hand-written vectors; every vector is also read
//! one byte at a time and in every two-way cut and must give the same events.

mod common;
use common::*;
use kaisse::{Limits, Parser, Refusal, check_response};

/// Reads `s` whole, byte by byte and in all two-piece cuts: one answer.
fn same(s: &[u8]) -> Vec<Ev> {
    let whole = parse(s);
    let mut p = Parser::new(Limits::default());
    assert_eq!(run(&mut p, s, 1), (whole.clone(), None), "bytewise {s:?}");
    for cut in 0..=s.len() {
        let mut p = Parser::new(Limits::default());
        let mut evs = run(&mut p, &s[..cut], s.len().max(1)).0;
        evs.extend(run(&mut p, &s[cut..], s.len().max(1)).0);
        assert_eq!(evs, whole, "cut {cut} of {s:?}");
    }
    whole
}

#[test]
fn a_plain_event_and_the_default_type() {
    assert_eq!(same(b"data: hi\n\n"), [ev("message", "hi", "")]);
}

#[test]
fn the_three_line_ends_and_a_split_crlf() {
    let want = [ev("message", "a", ""), ev("message", "b", "")];
    assert_eq!(same(b"data:a\n\ndata:b\n\n"), want);
    assert_eq!(same(b"data:a\r\rdata:b\r\r"), want);
    assert_eq!(same(b"data:a\r\n\r\ndata:b\r\n\r\n"), want);
    // CR then LF is one end, not two: no extra blank line, so one event.
    assert_eq!(
        same(b"data:a\r\ndata:b\r\n\r\n"),
        [ev("message", "a\nb", "")]
    );
    // CR LF CR LF mixed with LF CR: LF then CR are two ends.
    assert_eq!(
        same(b"data:a\n\rdata:b\n\n"),
        [ev("message", "a", ""), ev("message", "b", "")]
    );
}

#[test]
fn a_cr_at_the_end_of_a_chunk_ends_the_line_at_once() {
    let mut p = Parser::new(Limits::default());
    let (n, e) = p.feed(b"data:x\r\r").unwrap();
    assert_eq!(n, 8);
    assert_eq!(e.map(|e| e.data), Some("x"));
    // The LF of a CRLF that arrives later is swallowed, not a blank line.
    let mut p = Parser::new(Limits::default());
    assert_eq!(p.feed(b"data:x\r").unwrap(), (7, None));
    assert_eq!(
        p.feed(b"\ndata:y\n\n").unwrap().1.map(|e| e.data),
        Some("x\ny")
    );
}

#[test]
fn the_byte_order_mark_is_dropped_once_at_the_start() {
    assert_eq!(same(b"\xEF\xBB\xBFdata:a\n\n"), [ev("message", "a", "")]);
    // A second one is not dropped: it spoils the field name.
    assert_eq!(same(b"\xEF\xBB\xBF\xEF\xBB\xBFdata:a\n\n"), []);
    // Cut inside the mark, and a start that only looks like it.
    assert_eq!(same(b"\xEF\xBBdata:a\n\n"), []);
    assert_eq!(same(b"\xEF\xBB\xBF\n\xEF\xBB\xBFdata:a\n\n"), []);
    // After a reset the mark is dropped again.
    let mut p = Parser::new(Limits::default());
    run(&mut p, b"data:a\n\n", 8);
    p.reset();
    assert_eq!(
        run(&mut p, b"\xEF\xBB\xBFdata:b\n\n", 99).0,
        [ev("message", "b", "")]
    );
}

#[test]
fn the_fields() {
    // One space after the colon goes, a second stays.
    assert_eq!(same(b"data:  x\n\n"), [ev("message", " x", "")]);
    assert_eq!(same(b"data:x\n\n"), same(b"data: x\n\n"));
    // No colon: the whole line is the name, the value is empty.
    assert_eq!(same(b"data\n\n"), [ev("message", "", "")]);
    assert_eq!(same(b"data\ndata\n\n"), [ev("message", "\n", "")]);
    // The colon splits at the first one only.
    assert_eq!(same(b"data: a:b\n\n"), [ev("message", "a:b", "")]);
    // Several data lines are joined by LF.
    assert_eq!(
        same(b"data: 1\ndata: 2\ndata:\ndata: 4\n\n"),
        [ev("message", "1\n2\n\n4", "")]
    );
    // The type is for one event; names are case sensitive; unknown ones go.
    assert_eq!(
        same(b"event: add\ndata: 1\n\ndata: 2\n\nEvent: x\nData: y\nfoo: bar\ndata: 3\n\n"),
        [
            ev("add", "1", ""),
            ev("message", "2", ""),
            ev("message", "3", "")
        ]
    );
    // The last event line wins; an empty one means the default.
    assert_eq!(same(b"event: a\nevent: b\ndata:1\n\n"), [ev("b", "1", "")]);
    assert_eq!(
        same(b"event: a\nevent:\ndata:1\n\n"),
        [ev("message", "1", "")]
    );
}

#[test]
fn an_event_without_data_is_not_dispatched_but_keeps_its_id_and_loses_its_type() {
    assert_eq!(same(b"event: x\n\ndata: 1\n\n"), [ev("message", "1", "")]);
    assert_eq!(same(b"id: 7\n\ndata: 1\n\n"), [ev("message", "1", "7")]);
    let mut p = Parser::new(Limits::default());
    run(&mut p, b"id: 7\n\n", 99);
    assert_eq!(p.last_event_id(), Some("7"));
}

#[test]
fn ids_stay_until_changed_and_an_empty_one_clears() {
    assert_eq!(
        same(b"id: 1\ndata: a\n\ndata: b\n\nid\ndata: c\n\nid: 2\nid:\ndata: d\n\n"),
        [
            ev("message", "a", "1"),
            ev("message", "b", "1"),
            ev("message", "c", ""),
            ev("message", "d", ""),
        ]
    );
    // The id applies when the event is dispatched, wherever the line is.
    assert_eq!(same(b"data: a\nid: 9\n\n"), [ev("message", "a", "9")]);
}

#[test]
fn an_id_with_a_nul_is_ignored_whole() {
    assert_eq!(
        same(b"id: 1\nid: a\0b\ndata: x\n\n"),
        [ev("message", "x", "1")]
    );
    // NUL elsewhere is data.
    assert_eq!(same(b"data: a\0b\n\n"), [ev("message", "a\0b", "")]);
}

#[test]
fn retry_is_digits_and_nothing_else() {
    let t = |s: &[u8]| {
        let mut p = Parser::new(Limits::default());
        run(&mut p, s, 99);
        p.retry_ms()
    };
    assert_eq!(t(b""), 3000);
    assert_eq!(t(b"retry: 1500\n\n"), 1500);
    assert_eq!(t(b"retry:0\n"), 0);
    assert_eq!(t(b"retry: 007\n"), 7);
    // Not digits only: unchanged. (An empty value included.)
    for bad in [
        &b"retry: -5\n"[..],
        b"retry: +5\n",
        b"retry: 5 \n",
        b"retry:  5\n",
        b"retry: 5s\n",
        b"retry: 1.5\n",
        b"retry:\n",
        b"retry\n",
        b"retry: \xD9\xA3\n",
        b"retry: 0x10\n",
    ] {
        assert_eq!(t(bad), 3000, "{bad:?}");
    }
    // A good one after a bad one still counts, and a bad one keeps the good.
    assert_eq!(t(b"retry: x\nretry: 9\nretry: -1\n"), 9);
}

#[test]
fn retry_is_capped_and_a_huge_one_is_the_cap() {
    let t = |s: &[u8], l: Limits| {
        let mut p = Parser::new(l);
        run(&mut p, s, 99);
        p.retry_ms()
    };
    let l = Limits::default();
    assert_eq!(t(b"retry: 60000\n", l), 60_000);
    assert_eq!(t(b"retry: 60001\n", l), 60_000);
    assert_eq!(t(b"retry: 999999999999999999999999999999\n", l), 60_000);
    assert_eq!(t(b"retry: 18446744073709551616\n", l), 60_000);
    let small = Limits {
        max_delay_ms: 10,
        ..l
    };
    assert_eq!(t(b"retry: 11\n", small), 10);
    // The default wait is under the cap too.
    assert_eq!(
        Parser::new(Limits {
            default_delay_ms: 5,
            max_delay_ms: 2,
            ..l
        })
        .retry_ms(),
        2
    );
}

#[test]
fn comments_are_skipped_and_counted() {
    let mut p = Parser::new(Limits::default());
    let (e, err) = run(&mut p, b": hi\ndata: a\n:\n\n:x\r\n", 1);
    assert_eq!((e, err), (vec![ev("message", "a", "")], None));
    assert_eq!(p.comments(), 3);
}

#[test]
fn a_half_finished_event_or_line_is_dropped_at_the_end_and_by_reset() {
    assert_eq!(same(b"data: a\n"), []);
    assert_eq!(same(b"data: a\n\ndata: b"), [ev("message", "a", "")]);
    let mut p = Parser::new(Limits::default());
    run(&mut p, b"id: 5\ndata: lost\nevent: e\ndata: par", 99);
    p.reset();
    // Neither the data, the type nor the unsent id survive the reset.
    assert_eq!(
        run(&mut p, b"data: new\n\n", 99).0,
        [ev("message", "new", "")]
    );
}

#[test]
fn the_id_carries_over_a_reset() {
    let mut p = Parser::new(Limits::default());
    run(&mut p, b"id: 42\ndata: a\n\nid: 43\ndata: lost", 99);
    assert_eq!(p.last_event_id(), Some("42"));
    p.reset();
    assert_eq!(p.last_event_id(), Some("42"));
    // The next stream's events carry it until they change it.
    assert_eq!(
        run(&mut p, b"data: b\n\n", 99).0,
        [ev("message", "b", "42")]
    );
}

#[test]
fn bad_utf8_is_the_replacement_character() {
    assert_eq!(same(b"data: a\xFFb\n\n"), [ev("message", "a\u{FFFD}b", "")]);
    assert_eq!(same(b"data: \xE2\x82\n\n"), [ev("message", "\u{FFFD}", "")]);
    // A good character split in the cut is whole.
    assert_eq!(same("data: €\n\n".as_bytes()), [ev("message", "€", "")]);
    // An invalid sequence does not swallow the line end after it.
    assert_eq!(
        same(b"data: \xE2\n\ndata: b\n\n"),
        [ev("message", "\u{FFFD}", ""), ev("message", "b", "")]
    );
    assert_eq!(same(b"event: \xFF\ndata: x\n\n"), [ev("\u{FFFD}", "x", "")]);
    assert_eq!(
        same(b"id: \xC0\ndata: x\n\n"),
        [ev("message", "x", "\u{FFFD}")]
    );
}

#[test]
fn the_standards_example_streams() {
    // 9.2.5 "Authoring notes" / the examples of the standard.
    assert_eq!(
        same(b": test stream\n\ndata: first event\nid: 1\n\ndata:second event\nid\n\ndata:  third event\n"),
        [ev("message", "first event", "1"), ev("message", "second event", "")]
    );
    assert_eq!(
        same(b"data\n\ndata\ndata\n\ndata:"),
        [ev("message", "", ""), ev("message", "\n", "")]
    );
    assert_eq!(
        same(b"data:test\n\ndata: test\n\n"),
        [ev("message", "test", ""), ev("message", "test", "")]
    );
}

#[test]
fn a_joined_content_type_is_read_as_fetch_does() {
    let ok = |v: &str| check_response(200, Some(v));
    // A repeated header, joined by the HTTP layer.
    assert_eq!(ok("text/event-stream, text/event-stream"), Ok(()));
    assert_eq!(
        ok("text/event-stream;charset=utf-8,text/event-stream"),
        Ok(())
    );
    // The last entry that is a type decides.
    assert_eq!(ok("text/html, text/event-stream"), Ok(()));
    assert_eq!(
        ok("text/event-stream, text/html"),
        Err(Refusal::ContentType)
    );
    assert_eq!(ok("text/event-stream, garbage"), Ok(()));
    assert_eq!(ok("text/event-stream, */*"), Ok(()));
    assert_eq!(ok("text/event-stream,"), Ok(()));
    assert_eq!(ok(",text/event-stream"), Ok(()));
    assert_eq!(ok("garbage, more garbage"), Err(Refusal::ContentType));
    assert_eq!(ok(","), Err(Refusal::ContentType));
}

#[test]
fn a_reply_is_checked_as_the_standard_says() {
    let ok = Some("text/event-stream");
    assert_eq!(check_response(200, ok), Ok(()));
    assert_eq!(
        check_response(200, Some("Text/Event-Stream; charset=utf-8")),
        Ok(())
    );
    assert_eq!(check_response(200, Some("  text/event-stream\t;x")), Ok(()));
    assert_eq!(check_response(204, ok), Err(Refusal::NoContent));
    assert_eq!(check_response(204, None), Err(Refusal::NoContent));
    for s in [
        100, 201, 205, 206, 301, 304, 307, 400, 401, 404, 429, 500, 502, 503, 0, 999,
    ] {
        assert_eq!(check_response(s, ok), Err(Refusal::Status(s)), "{s}");
    }
    for ct in [
        None,
        Some(""),
        Some("text/html"),
        Some("text/event-streams"),
        Some("xtext/event-stream"),
        Some("text/event-stream, text/html"),
        Some("application/json; text/event-stream"),
        Some(";text/event-stream"),
        Some("text/event-stream\0"),
        Some("text/ event-stream"),
    ] {
        assert_eq!(check_response(200, ct), Err(Refusal::ContentType), "{ct:?}");
    }
}
