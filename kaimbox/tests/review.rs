//! The files review r369 named.

use kaimbox::{Error, Format, Limits, Reader, read};

const ENV_A: &str = "From alice@a.example Fri Jul  8 12:08:34 2011";
const ENV_B: &str = "From bob@b.example Sat Jul  9 09:00:00 2011";
const ENV_X: &str = "From x@x.example Sun Jul 10 10:00 2011";

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// HIGH 1: a body whose first line is an envelope, under an exact length,
/// is one message: the header's blank line is no part of the sum.
#[test]
fn an_envelope_at_the_top_of_a_body_is_held_to_the_length() {
    for eol in ["\n", "\r\n"] {
        let body = [ENV_X, "X-Injected: yes", "", "the rest", ""].join(eol);
        let file = [
            ENV_A,
            "Subject: one",
            &format!("Content-Length: {}", body.len()),
            "",
            &body,
            ENV_B,
            "Subject: two",
            "",
            "two",
            "",
        ]
        .join(eol);
        for format in [Format::Mboxcl, Format::Mboxcl2] {
            let messages = read(file.as_bytes(), format, Limits::default()).unwrap();
            assert_eq!(messages.len(), 2, "{format:?} {eol:?}");
            assert!(messages[0].by_length);
            let part = messages[0].mime(&kaimail::Limits::default()).unwrap();
            assert_eq!(part.headers.get("x-injected"), None);
            assert_eq!(part.headers.get("subject"), Some("one"));
            assert!(text(&messages[0].bytes).contains("X-Injected: yes"));
        }
    }
}

/// HIGH 2: 10^5 tiny pieces held under a huge length cost a few steps
/// each, not a re-sum of what is held.
#[test]
fn holding_many_pieces_is_linear() {
    let pieces = 100_000;
    let file = format!("{ENV_A}\nContent-Length: 999999999999\n\nx\n\n")
        + &"From a Mon Jan 1 1:00 2011\n\n".repeat(pieces);
    let mut reader = Reader::new(Format::Mboxcl2, Limits::default());
    reader.push(file.as_bytes()).unwrap();
    reader.finish().unwrap();
    let messages = std::iter::from_fn(|| reader.take_message()).count();
    assert_eq!(messages, pieces + 1);
    assert!(reader.steps() < 5 * pieces as u64, "{}", reader.steps());
}

/// MEDIUM: an honest length on a message well under the cap joins its
/// pieces however many inner envelope lines it has.
#[test]
fn an_honest_length_under_the_cap_is_used() {
    let mut body = String::new();
    while body.len() < 27_000 {
        body.push_str("From a Jan 1 1:00 2011\nx\n\n");
    }
    let file = format!(
        "{ENV_A}\nContent-Length: {}\n\n{body}\n{ENV_B}\n\nnext\n",
        body.len()
    );
    let limits = Limits {
        max_message: 200_000,
        ..Limits::default()
    };
    let messages = read(file.as_bytes(), Format::Mboxcl2, limits).unwrap();
    assert_eq!(messages.len(), 2);
    assert!(messages[0].by_length);
    assert!(body.matches("From a").count() >= 1000);
}

/// LOW 1: a stale length on one message leaves the next one's own length
/// in force.
#[test]
fn each_message_is_held_to_its_own_length() {
    let body = format!("b\n\n{ENV_X}\nX-Injected: yes\n");
    let file = format!(
        "{ENV_A}\nContent-Length: 99999\n\nstale\n\n\
         {ENV_B}\nContent-Length: {}\n\n{body}\n{ENV_A}\n\nlast\n",
        body.len()
    );
    let messages = read(file.as_bytes(), Format::Mboxcl2, Limits::default()).unwrap();
    assert_eq!(messages.len(), 3, "{messages:?}");
    assert!(!messages[0].by_length && messages[1].by_length);
    let part = messages[1].mime(&kaimail::Limits::default()).unwrap();
    assert_eq!(part.headers.get("x-injected"), None);
}

/// LOW 3: without a blank line before it, an envelope line separates only
/// in mboxrd.
#[test]
fn a_separator_without_a_blank_line_splits_only_mboxrd() {
    let file = format!("{ENV_A}\n\none\n{ENV_B}\n\ntwo\n");
    let rd = read(file.as_bytes(), Format::Mboxrd, Limits::default()).unwrap();
    assert_eq!(rd.len(), 2);
    for format in [Format::Mboxo, Format::Mboxcl, Format::Mboxcl2] {
        assert_eq!(
            read(file.as_bytes(), format, Limits::default())
                .unwrap()
                .len(),
            1
        );
    }
}

/// LOW 4: after a failed push, finish gives that error, and the message
/// being read when it failed is not handed out cut.
#[test]
fn finish_after_an_error_gives_the_error_and_no_cut_message() {
    let limits = Limits {
        max_line: 64,
        ..Limits::default()
    };
    let mut reader = Reader::new(Format::Mboxo, limits);
    let file = format!("{ENV_A}\nSubject: a\n\nbody\n{}\n", "x".repeat(70));
    let error = Error::LineTooLong { line: 5 };
    assert_eq!(reader.push(file.as_bytes()), Err(error));
    assert_eq!(reader.finish(), Err(error));
    assert!(reader.take_message().is_none());
}

/// rc233 HIGH: an honest length over many tiny pieces, well under the cap,
/// joins them: the hold judges what waits by its text, not its memory.
#[test]
fn an_honest_length_over_many_tiny_pieces_is_used() {
    let limits = Limits {
        max_message: 2 << 20,
        ..Limits::default()
    };
    let pieces = limits.max_message / 30;
    let body = "From  Jan 1 1:00 2011\n\n".repeat(pieces);
    let file = format!(
        "{ENV_A}\nContent-Length: {}\n\n{body}\n{ENV_B}\nX-Injected: no\n\nnext\n",
        body.len()
    );
    let messages = read(file.as_bytes(), Format::Mboxcl2, limits).unwrap();
    assert_eq!(messages.len(), 2);
    assert!(messages[0].by_length);
}

/// rc233 MEDIUM 1: after a large message, a waiting length still joins.
#[test]
fn a_large_message_leaves_room_for_the_next_length() {
    let limits = Limits {
        max_message: 1 << 20,
        ..Limits::default()
    };
    let big = "x".repeat(900_000);
    let body = format!("a\n\n{ENV_X}\nX-Injected: yes\n");
    let file = format!(
        "{ENV_A}\nContent-Length: {}\n\n{big}\n\n{ENV_B}\nContent-Length: {}\n\n{body}\n{ENV_A}\n\nlast\n",
        big.len() + 1,
        body.len()
    );
    let messages = read(file.as_bytes(), Format::Mboxcl2, limits).unwrap();
    assert_eq!(messages.len(), 3, "{}", messages.len());
    assert!(messages[1].by_length);
}

/// rc233 MEDIUM 2: a body that ends in a blank line, at the end of a file
/// with no separator blank after it, keeps that line.
#[test]
fn a_last_body_ending_in_a_blank_line_keeps_it() {
    let body = format!("a\n\n{ENV_X}\nb\n\n");
    let file = format!("{ENV_A}\nContent-Length: {}\n\n{body}", body.len());
    let messages = read(file.as_bytes(), Format::Mboxcl2, Limits::default()).unwrap();
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(messages[0].by_length);
    assert!(
        text(&messages[0].bytes).ends_with(&body),
        "{:?}",
        text(&messages[0].bytes)
    );
}

/// rc239 MEDIUM 3: in mboxcl2 an honest length just past the cap, over
/// inner envelopes, is a message too large, never a split that injects.
#[test]
fn an_honest_length_past_the_cap_is_too_large_in_mboxcl2() {
    let limits = Limits {
        max_message: 2 << 20,
        ..Limits::default()
    };
    // 23 bytes a piece: 91,180 fit under 2 MiB; these pass it.
    for pieces in [91_200, 100_000] {
        let body = "From  Jan 1 1:00 2011\n\n".repeat(pieces) + "X-Injected: yes\n";
        let file = format!(
            "{ENV_A}\nContent-Length: {}\n\n{body}\n{ENV_B}\n\nnext\n",
            body.len()
        );
        let read = read(file.as_bytes(), Format::Mboxcl2, limits.clone()).map(|m| m.len());
        assert_eq!(read, Err(Error::MessageTooLarge { message: 1 }), "{pieces}");
    }
}

/// rc239 MEDIUM 2: zones of any region, before or after the year and in
/// RFC 2822 order, read; a file of CET then CEST envelopes is 3 messages.
#[test]
fn every_regions_zones_read() {
    let file = "From a@b Mon Jan  1 00:00:00 CET 2024\nContent-Length: 2\n\nx\n\n\
        From a@b Mon Jul  1 00:00:00 CEST 2024\nContent-Length: 2\n\ny\n\n\
        From a@b Mon Jul  1 00:00:00 CEST 2024\nContent-Length: 2\n\nz\n";
    for format in [
        Format::Mboxo,
        Format::Mboxrd,
        Format::Mboxcl,
        Format::Mboxcl2,
    ] {
        assert_eq!(
            read(file.as_bytes(), format, Limits::default()).map(|m| m.len()),
            Ok(3),
            "{format:?}"
        );
    }
}

/// rc239 LOW 4: a message of exactly the cap before a separator reads.
#[test]
fn a_message_of_exactly_the_cap_reads() {
    let head = format!("{ENV_A}\n");
    let data = format!("{}\n", "x".repeat(199));
    let file = format!("{head}{data}\n{ENV_B}\n\nnext\n");
    let limits = Limits {
        max_message: 200,
        ..Limits::default()
    };
    assert_eq!(
        read(file.as_bytes(), Format::Mboxo, limits.clone()).map(|m| m.len()),
        Ok(2)
    );
    let over = format!("{head}{}\n\n{ENV_B}\n\nnext\n", "x".repeat(200));
    assert_eq!(
        read(over.as_bytes(), Format::Mboxo, limits),
        Err(Error::MessageTooLarge { message: 1 })
    );
}

/// Reads `file` in chunks of `size`, taking messages as they come: the
/// count, or the first error.
fn streamed(file: &str, format: Format, limits: &Limits, size: usize) -> Result<usize, Error> {
    let mut reader = Reader::new(format, limits.clone());
    let mut count = 0;
    for chunk in file.as_bytes().chunks(size) {
        reader.push(chunk)?;
        count += std::iter::from_fn(|| reader.take_message()).count();
    }
    reader.finish()?;
    Ok(count + std::iter::from_fn(|| reader.take_message()).count())
}

fn plain(n: usize) -> String {
    format!("{ENV_A}\n\nx\n\n").repeat(n)
}

/// rc241 HIGH 1: an error is returned wherever it is found, after 63, 64 or
/// 70 messages, by read() and by a stream alike.
#[test]
fn errors_surface_however_many_messages_come_first() {
    let cap = Limits {
        max_message: 120,
        ..Limits::default()
    };
    let body = format!("a\n\n{ENV_B}\n{}\n", "b".repeat(100));
    let over = format!("{ENV_A}\nContent-Length: {}\n\n{body}\n", body.len());
    for n in [63, 64, 70] {
        let file = plain(n) + &over + &plain(5);
        let want = Err(Error::MessageTooLarge { message: n + 1 });
        assert_eq!(
            read(file.as_bytes(), Format::Mboxcl2, cap.clone()).map(|m| m.len()),
            want,
            "{n}"
        );
        assert_eq!(
            streamed(&file, Format::Mboxcl2, &cap, 64 << 10),
            want,
            "{n}"
        );
    }
    // Past the count cap, with a joined message among them.
    let count = Limits {
        max_messages: 100,
        ..Limits::default()
    };
    let joined_body = format!("a\n\n{ENV_B}\nb\n");
    let joined = format!(
        "{ENV_A}\nContent-Length: {}\n\n{joined_body}\n",
        joined_body.len()
    );
    let file = plain(70) + &joined + &plain(40);
    assert_eq!(
        read(file.as_bytes(), Format::Mboxcl2, count).map(|m| m.len()),
        Err(Error::TooManyMessages)
    );
}

/// rc241 LOW 2: in mboxcl2 a stale length with more than the cap of mail
/// after it fails the whole file: a body past the cap is too large, and
/// which pieces it would have been is not known.
#[test]
fn a_stale_length_before_more_than_the_cap_fails_in_mboxcl2() {
    let cap = Limits {
        max_message: 120,
        ..Limits::default()
    };
    let file = format!("{ENV_A}\nContent-Length: 999999999\n\nx\n\n") + &plain(100);
    for n in [0, 63, 70] {
        let file = plain(n) + &file;
        assert_eq!(
            read(file.as_bytes(), Format::Mboxcl2, cap.clone()).map(|m| m.len()),
            Err(Error::MessageTooLarge { message: n + 1 }),
            "{n}"
        );
    }
    // In mboxcl the split stands.
    let file = format!("{ENV_A}\nContent-Length: 999999999\n\nx\n\n") + &plain(100);
    assert_eq!(
        read(file.as_bytes(), Format::Mboxcl, cap).map(|m| m.len()),
        Ok(101)
    );
}

/// rc241 MEDIUM: the same file gives the same result whatever the chunks.
#[test]
fn chunk_size_changes_nothing() {
    let cap = Limits {
        max_message: 1000,
        ..Limits::default()
    };
    let later = plain(100);
    // A length that points into the 90th message after it.
    let into = plain(89).len() + 5;
    let file = plain(70) + &format!("{ENV_A}\nContent-Length: {into}\n\nx\n\n") + &later;
    let whole = read(file.as_bytes(), Format::Mboxcl2, cap.clone()).map(|m| m.len());
    for size in [64 << 10, 4096, 512, 64] {
        assert_eq!(
            streamed(&file, Format::Mboxcl2, &cap, size),
            whole,
            "{size}"
        );
    }
}
