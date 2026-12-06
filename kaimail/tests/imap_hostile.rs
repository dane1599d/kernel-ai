//! A hostile server, and a hostile caller: the IMAP client refuses a huge
//! literal, an unterminated response, deep nesting and a command with a line
//! break in it, and it never panics.

mod common;
use common::*;
use kaimail::imap::*;
use kaimail::{Credentials, Error};

fn in_inbox() -> Imap {
    let mut c = logged_in();
    let t = c.select("INBOX", false).unwrap();
    serve(&mut c, &format!("{t} OK done\r\n"));
    c.take_output();
    c
}

#[test]
fn a_huge_literal_is_refused_when_announced_not_after_buffering_it() {
    for size in [
        "4294967295",
        "99999999999999999999999",
        "4194305",
        "18446744073709551616",
    ] {
        let mut c = in_inbox();
        c.fetch("1", &[FetchAttr::Flags], false).unwrap();
        let err = c
            .feed(format!("* 1 FETCH (BODY[] {{{size}}}\r\n").as_bytes())
            .unwrap_err();
        // Over the ceiling, or too many digits to be a size at all.
        assert!(
            matches!(
                err,
                Error::TooLarge("literal") | Error::Malformed("literal size")
            ),
            "{size}: {err:?}"
        );
        assert_eq!(drain(&mut c).len(), 0);
        assert!(c.feed(b"x").is_err(), "the connection is dead");
    }
}

#[test]
fn a_literal_at_the_ceiling_is_read_and_the_ceiling_is_the_callers() {
    let mut cfg = Config::new(true);
    cfg.max_literal = 10;
    let mut c = Imap::new(cfg);
    c.feed(b"* OK hi\r\n* LIST () NIL {10}\r\n0123456789\r\n")
        .unwrap();
    assert_eq!(drain(&mut c).len(), 2);
    assert!(c.feed(b"* LIST () NIL {11}\r\n").is_err());
}

#[test]
fn many_small_literals_cannot_add_up_past_the_response_ceiling() {
    let mut cfg = Config::new(true);
    cfg.max_literal = 1000;
    cfg.max_response = 5000;
    let mut c = Imap::new(cfg);
    c.feed(b"* OK hi\r\n").unwrap();
    let mut wire = String::from("* 1 FETCH (");
    for _ in 0..20 {
        wire.push_str(&format!("BODY[] {{900}}\r\n{}", "x".repeat(900)));
    }
    let err = c.feed(wire.as_bytes()).unwrap_err();
    assert_eq!(err, Error::TooLarge("response"));
}

#[test]
fn an_unterminated_line_is_refused_at_the_ceiling_and_truncation_is_reported() {
    let mut c = imap(true);
    c.feed(b"* OK hi\r\n").unwrap();
    // Short of the ceiling it just waits; the end of the stream is truncation.
    c.feed(b"* LIST () \"/\" INBO").unwrap();
    assert_eq!(c.finish(), Err(Error::Truncated));
    let mut c = imap(true);
    c.feed(b"* OK hi\r\n").unwrap();
    let junk = vec![b'a'; 20 * 1024];
    assert_eq!(c.feed(&junk).unwrap_err(), Error::TooLarge("response line"));
    // A response cut inside its literal.
    let mut c = imap(true);
    c.feed(b"* OK hi\r\n* LIST () NIL {10}\r\n0123").unwrap();
    assert_eq!(c.finish(), Err(Error::Truncated));
    // A command unanswered when the stream ends.
    let mut c = logged_in();
    c.noop().unwrap();
    assert_eq!(c.finish(), Err(Error::Truncated));
}

#[test]
fn deep_nesting_is_refused_without_recursing_past_the_ceiling() {
    for depth in [17usize, 100, 4000] {
        let mut c = in_inbox();
        c.fetch("1", &[FetchAttr::Flags], false).unwrap();
        let wire = format!("* 1 FETCH {}{}\r\n", "(".repeat(depth), ")".repeat(depth));
        assert_eq!(c.feed(wire.as_bytes()), Err(Error::TooDeep), "{depth}");
    }
    // Past the line ceiling it is the line that is refused.
    let mut c = in_inbox();
    let wire = format!("* 1 FETCH {}\r\n", "(".repeat(100_000));
    assert!(matches!(c.feed(wire.as_bytes()), Err(Error::TooLarge(_))));
    let mut c = in_inbox();
    let wire = format!("* 1 FETCH {}{}\r\n", "(".repeat(16), ")".repeat(16));
    // Sixteen deep is allowed (and then is not a FETCH list of pairs).
    let _ = c.feed(wire.as_bytes());
}

#[test]
fn a_flood_of_items_is_refused_at_its_own_ceiling() {
    // Under the line and response ceilings, over the item ceiling.
    let mut cfg = Config::new(true);
    cfg.max_items = 100;
    let mut c = Imap::new(cfg);
    c.feed(b"* OK hi\r\n").unwrap();
    assert!(
        c.feed(format!("* FLAGS ({})\r\n", "a ".repeat(90).trim_end()).as_bytes())
            .is_ok()
    );
    let wire = format!("* FLAGS ({})\r\n", "a ".repeat(150).trim_end());
    assert!(wire.len() < 1000);
    assert_eq!(
        c.feed(wire.as_bytes()),
        Err(Error::TooLarge("response items"))
    );
}

#[test]
fn a_literal_size_written_oddly_is_refused_by_the_framer_and_never_overflows() {
    for size in [
        "+18446744073709551615",
        "+5",
        "5++",
        "++5",
        "+",
        "18446744073709551615+",
        "0x10",
        "-1",
        "1 2",
        "5+5",
        "000000000000000005",
    ] {
        for wire in [
            format!("* LIST () NIL {{{size}}}\r\nabcde\r\n"),
            format!("* 1 FETCH (BODY[] {{{size}}}\r\nabcde)\r\n"),
        ] {
            let mut c = imap(true);
            c.feed(b"* OK hi\r\n").unwrap();
            let r = c.feed(wire.as_bytes());
            // A size that is not plain digits is an error, or not a literal at
            // all (a `{...}` with other characters in it is text), never a panic.
            if size.bytes().all(|b| b.is_ascii_digit() || b == b'+') {
                assert!(r.is_err(), "{size:?}");
            }
        }
    }
    // The exact forms: one `+` after the digits is the non-synchronizing form.
    let mut c = imap(true);
    c.feed(b"* OK hi\r\n* LIST () NIL {5+}\r\nabcde\r\n")
        .unwrap();
    assert_eq!(drain(&mut c).len(), 2);
    // And a size the parser would read differently from the framer cannot be
    // made: both are one function.
    let mut c = imap(true);
    c.feed(b"* OK hi\r\n").unwrap();
    assert!(
        c.feed(b"* LIST () NIL {+18446744073709551615}\r\n")
            .is_err()
    );
}

fn seconds(f: impl FnOnce()) -> f64 {
    let t = std::time::Instant::now();
    f();
    t.elapsed().as_secs_f64()
}

/// A response of `lines` short lines, each continued by an empty literal, fed
/// 16 bytes at a time and never finished.
fn feed_a_long_response(lines: usize) -> f64 {
    let mut cfg = Config::new(true);
    cfg.max_response = 64 * 1024 * 1024;
    let mut c = Imap::new(cfg);
    c.feed(b"* OK hi\r\n").unwrap();
    let mut wire = b"* 1 FETCH (".to_vec();
    for _ in 0..lines {
        wire.extend_from_slice(b"A {0}\r\n");
    }
    seconds(|| {
        for piece in wire.chunks(16) {
            c.feed(piece).unwrap();
        }
    })
}

#[test]
fn the_work_grows_with_the_bytes_not_with_the_pieces_they_come_in() {
    // Sixteen times the bytes: about sixteen times the work, not 256.
    let small = feed_a_long_response(4_000).max(0.002);
    let big = feed_a_long_response(64_000);
    assert!(big < small * 80.0 && big < 5.0, "{small} s, then {big} s");
}

#[test]
fn many_responses_in_one_read_are_not_a_quadratic_walk() {
    let mut c = imap(true);
    let mut wire = b"* OK hi\r\n".to_vec();
    for i in 0..60_000 {
        wire.extend_from_slice(format!("* {i} EXISTS\r\n").as_bytes());
    }
    let t = seconds(|| c.feed(&wire).unwrap());
    assert_eq!(drain(&mut c).len(), 60_001);
    assert!(t < 5.0, "{t}");
}

#[test]
fn a_line_that_does_not_end_in_crlf_is_refused() {
    let mut c = imap(true);
    assert_eq!(
        c.feed(b"* OK hi\n").unwrap_err(),
        Error::Malformed("line end is not CRLF")
    );
}

#[test]
fn a_line_break_in_an_argument_never_reaches_the_wire() {
    let mut c = in_inbox();
    for bad in ["a\r\nA1 LOGOUT", "a\nb", "a\rb", "a\0b"] {
        assert!(
            matches!(c.select(bad, false), Err(Error::Injection(_))),
            "{bad:?}"
        );
        assert!(matches!(c.list(bad, "*"), Err(Error::Injection(_))));
        assert!(matches!(c.list("", bad), Err(Error::Injection(_))));
    }
    assert_eq!(sent(&mut c), "");
    // Nothing is pending after a refusal.
    assert!(c.noop().is_ok());
    let mut d = imap(true);
    serve(&mut d, "* OK hi\r\n");
    assert!(matches!(
        d.login(&Credentials::new(b"u\r\nA2 LOGOUT", b"p")),
        Err(Error::Injection(_))
    ));
    assert!(matches!(
        d.login(&Credentials::new(b"u", b"p\nq")),
        Err(Error::Injection(_))
    ));
    assert_eq!(sent(&mut d), "");
}

#[test]
fn a_tag_nobody_waits_on_ends_the_connection() {
    let mut c = in_inbox();
    let tag = c.noop().unwrap();
    assert!(c.feed(b"zz9 OK what\r\n").is_err());
    assert!(c.feed(format!("{tag} OK\r\n").as_bytes()).is_err());
    let mut c = in_inbox();
    assert!(c.feed(b"k0099 OK nothing is waiting\r\n").is_err());
    let mut c = in_inbox();
    assert!(c.feed(b"+ nothing asked\r\n").is_err());
    let mut c = imap(true);
    assert!(c.feed(b"* 3 EXISTS\r\n").is_err(), "before the greeting");
}

#[test]
fn malformed_responses_are_errors_not_panics() {
    for wire in [
        "* 1 FETCH (UID)\r\n",
        "* 1 FETCH UID 5\r\n",
        "* 1 FETCH (\"x\" 1)\r\n",
        "* LIST (\\A) \"/\"\r\n",
        "* LIST (\\A \"/\" X\r\n",
        "* 1 FETCH (BODY[HEADER {3}\r\nabc)\r\n",
        "* 1 FETCH (ENVELOPE (NIL))\r\n",
        "* 1 FETCH (BODY[] \"abc\r\n",
        "* 99999999999999999999 EXISTS\r\n",
        "* OK [CAPABILITY\r\n",
        "\r\n",
        "*\r\n",
        "* \r\n",
        "k1 BYE bye\r\n",
        "k1\r\n",
        "+\r\n",
    ] {
        let mut c = imap(true);
        c.feed(b"* OK hi\r\n").unwrap();
        let _ = c.feed(wire.as_bytes());
        let _ = c.finish();
    }
}

#[test]
fn random_and_mutated_streams_never_panic() {
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let corpus: Vec<Vec<u8>> = vec![
        b"* OK [CAPABILITY IMAP4rev2] hi\r\n".to_vec(),
        b"* 12 FETCH (FLAGS (\\Seen) UID 4 RFC822.SIZE 9 BODY[HEADER] {5}\r\nabcde ENVELOPE (NIL \"s\" ((\"n\" NIL \"a\" \"b\")) NIL NIL NIL NIL NIL NIL \"<id>\"))\r\n".to_vec(),
        b"* LIST (\\Noselect) \"/\" \"A\"\r\n* 4 EXISTS\r\n* STATUS INBOX (MESSAGES 3 UIDNEXT 9)\r\nk1 OK done\r\n".to_vec(),
    ];
    for _ in 0..4000 {
        let mut m = corpus[next() as usize % corpus.len()].clone();
        for _ in 0..1 + next() % 4 {
            let at = next() as usize % m.len();
            match next() % 3 {
                0 => m[at] = next() as u8,
                1 => m.insert(at, next() as u8),
                _ => m.truncate(at.max(1)),
            }
        }
        let mut c = imap(true);
        // Whole, then in two pieces.
        let _ = c.feed(&m);
        while c.poll().is_some() {}
        let cut = next() as usize % (m.len() + 1);
        let mut c = imap(true);
        let _ = c.feed(&m[..cut]).and_then(|_| c.feed(&m[cut..]));
        let _ = c.finish();
    }
    let mut c = imap(true);
    for _ in 0..200 {
        let junk: Vec<u8> = (0..300).map(|_| next() as u8).collect();
        let _ = c.feed(&junk);
    }
}
