//! Hostile mbox files: each ends in a named error or a defined split, never
//! a panic, and a forged `From ` brings no headers in.

use kaimbox::{Error, Format, Limits, Message, Reader, read};

const ENV_A: &str = "From alice@a.example Fri Jul  8 12:08:34 2011";
const ENV_B: &str = "From bob@b.example Sat Jul  9 09:00:00 2011";
const ALL: [Format; 4] = [
    Format::Mboxo,
    Format::Mboxrd,
    Format::Mboxcl,
    Format::Mboxcl2,
];

fn texts(messages: &[Message]) -> Vec<String> {
    messages
        .iter()
        .map(|m| String::from_utf8_lossy(&m.bytes).into_owned())
        .collect()
}

/// `From ` in a body that follows no blank line, or that reads as prose,
/// splits nothing: the forged headers after it stay body. (In mboxrd, whose
/// writers quote every body `From `, an envelope line is a separator: the
/// defined split.)
#[test]
fn an_unquoted_from_in_a_body_splits_nothing() {
    let file = format!(
        "{ENV_A}\nSubject: one\n\nHello\n{ENV_B}\nX-Injected: yes\n\n\
         From the start, we knew.\nFrom here on out\n\n\
         From 9:00 to 17:00 on 12 May 2025 the office is shut.\n"
    );
    let messages = read(file.as_bytes(), Format::Mboxrd, Limits::default()).unwrap();
    assert_eq!(texts(&messages)[0], "Subject: one\n\nHello\n");
    for format in [Format::Mboxo, Format::Mboxcl, Format::Mboxcl2] {
        let messages = read(file.as_bytes(), format, Limits::default()).unwrap();
        assert_eq!(messages.len(), 1, "{format:?}");
        let part = messages[0].mime(&kaimail::Limits::default()).unwrap();
        assert_eq!(part.headers.get("x-injected"), None);
        assert!(texts(&messages)[0].contains("X-Injected: yes"));
    }
}

/// An envelope line right after a blank line in a body is, in mboxo, a
/// separator: the defined split. The new message's headers are only what
/// follows that line, and the first message keeps its own.
#[test]
fn an_unquoted_envelope_after_a_blank_line_is_the_defined_split() {
    let file = format!("{ENV_A}\nSubject: one\n\nHello\n\n{ENV_B}\nX-Injected: yes\n\nrest\n");
    let messages = read(file.as_bytes(), Format::Mboxo, Limits::default()).unwrap();
    assert_eq!(
        texts(&messages),
        ["Subject: one\n\nHello\n", "X-Injected: yes\n\nrest\n"]
    );
    let first = messages[0].mime(&kaimail::Limits::default()).unwrap();
    assert_eq!(first.headers.get("x-injected"), None);
}

/// A length into the middle of a message, short of the body, or past a
/// file whose rest is within the cap: the `From ` rule's split stands. (Past
/// the cap in mboxcl2, a message too large: see below.)
#[test]
fn a_content_length_that_disagrees_changes_nothing() {
    for length in ["99999", "3", "20", "18446744073709551615", "-1", "0x10"] {
        let file = format!(
            "{ENV_A}\nContent-Length: {length}\n\nHello there\n\n{ENV_B}\nSubject: b\n\nmore text\n\n\
             {ENV_A}\nSubject: c\n\nc\n"
        );
        for format in [Format::Mboxcl, Format::Mboxcl2] {
            let messages = read(file.as_bytes(), format, Limits::default()).unwrap();
            assert_eq!(messages.len(), 3, "{length} {format:?}");
            assert!(messages.iter().all(|m| !m.by_length), "{length}");
            assert!(texts(&messages)[0].ends_with("\n\nHello there\n"));
        }
    }
    // A length that would join pieces past the message cap: in mboxcl, whose
    // writers quote body `From ` lines, the From rule's split stands; in
    // mboxcl2, whose bodies are not quoted, the message is too large.
    let body = format!("a\n\n{ENV_B}\n{}\n", "b".repeat(100));
    let file = format!("{ENV_A}\nContent-Length: {}\n\n{body}", body.len());
    let small = Limits {
        max_message: 120,
        ..Limits::default()
    };
    let messages = read(file.as_bytes(), Format::Mboxcl, small.clone()).unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(
        read(file.as_bytes(), Format::Mboxcl2, small),
        Err(Error::MessageTooLarge { message: 1 })
    );
}

/// A length its pieces pass is let go at once: the message comes before
/// the file ends, not held to the end.
#[test]
fn a_length_passed_lets_the_message_go_at_once() {
    let mut reader = Reader::new(Format::Mboxcl2, Limits::default());
    let first = format!(
        "{ENV_A}\nContent-Length: 10\n\nHello\n\n{ENV_B}\nSubject: b\n\nmore text here\n\n"
    );
    reader.push(first.as_bytes()).unwrap();
    reader.push(format!("{ENV_A}\n").as_bytes()).unwrap();
    let message = reader
        .take_message()
        .expect("the first message, before the file ends");
    assert!(String::from_utf8_lossy(&message.bytes).ends_with("\n\nHello\n"));
    assert!(!message.by_length);
}

/// A 2 GiB line, fed in 1 MiB chunks: refused at the line cap, with no
/// more than the cap ever held.
#[test]
fn a_two_gib_line_is_refused_at_the_cap() {
    let chunk = vec![b'a'; 1 << 20];
    for start in [format!("{ENV_A}\nSubject: x\n\n"), String::new()] {
        let mut reader = Reader::new(Format::Mboxrd, Limits::default());
        reader.push(start.as_bytes()).unwrap();
        let line = start.matches('\n').count() as u64 + 1;
        let mut pushed = 0u64;
        let error = loop {
            match reader.push(&chunk) {
                Ok(()) => pushed += 1,
                Err(error) => break error,
            }
            // Checked as it goes: a regression fails at the cap's next
            // chunk, not after 2 GiB.
            assert!(pushed <= 1, "a chunk past the line cap was taken");
        };
        assert_eq!(error, Error::LineTooLong { line });
        // The error stays: nothing more is read.
        assert_eq!(reader.push(b"\n"), Err(error));
        assert_eq!(reader.finish(), Err(error));
    }
    // A last line with no line end is held to the same cap.
    let small = Limits {
        max_line: 10,
        ..Limits::default()
    };
    let file = format!("{ENV_A}\n\n{}", "z".repeat(11));
    let small_env = Limits {
        max_line: 64,
        ..small
    };
    assert_eq!(
        read(file.as_bytes(), Format::Mboxrd, small_env.clone()).map(|m| m.len()),
        Ok(1)
    );
    let file = format!("{ENV_A}\n\n{}", "z".repeat(65));
    assert_eq!(
        read(file.as_bytes(), Format::Mboxrd, small_env),
        Err(Error::LineTooLong { line: 3 })
    );
}

/// NUL bytes pass through as message bytes; an envelope holding one is no
/// separator.
#[test]
fn nul_bytes_are_bytes_and_make_no_separator() {
    let file = format!(
        "{ENV_A}\nSubject: n\0l\n\nbo\0dy\n\nFrom b\0b@b.example Sat Jul  9 09:00:00 2011\nX: y\n\n\0\n"
    );
    for format in ALL {
        let messages = read(file.as_bytes(), format, Limits::default()).unwrap();
        assert_eq!(messages.len(), 1, "{format:?}");
        assert!(messages[0].bytes.contains(&0));
        let _ = messages[0].mime(&kaimail::Limits::default());
    }
    // A NUL before the first envelope: no separator.
    assert_eq!(
        read(
            format!("\0{ENV_A}\n").as_bytes(),
            Format::Mboxo,
            Limits::default()
        ),
        Err(Error::NoSeparator)
    );
}

#[test]
fn a_file_with_no_separators_is_a_named_error() {
    for file in [
        &b"Subject: not mbox\n\nbody\n"[..],
        b"From: alice@a.example\nSubject: x\n\nbody\n",
        b"From the start\n",
        b"\n\n>From a@b Fri Jul 8 12:08 2011\n",
        b"\xff\xfe\x00junk",
    ] {
        for format in ALL {
            assert_eq!(
                read(file, format, Limits::default()),
                Err(Error::NoSeparator)
            );
        }
    }
}

#[test]
fn message_size_and_count_are_capped() {
    let file = format!("{ENV_A}\n\n{}\n", "x".repeat(200));
    let small = Limits {
        max_message: 100,
        ..Limits::default()
    };
    assert_eq!(
        read(file.as_bytes(), Format::Mboxrd, small),
        Err(Error::MessageTooLarge { message: 1 })
    );
    let file = format!("{ENV_A}\n\nx\n\n").repeat(11);
    let few = Limits {
        max_messages: 10,
        ..Limits::default()
    };
    assert_eq!(
        read(file.as_bytes(), Format::Mboxrd, few),
        Err(Error::TooManyMessages)
    );
    let ten = file.as_bytes()[..file.len() / 11 * 10].to_vec();
    let few = Limits {
        max_messages: 10,
        ..Limits::default()
    };
    assert_eq!(read(&ten, Format::Mboxrd, few).map(|m| m.len()), Ok(10));
}

/// Random pieces of mbox, in random chunks, never panic.
#[test]
fn arbitrary_input_never_panics() {
    let pieces: [&[u8]; 16] = [
        ENV_A.as_bytes(),
        ENV_B.as_bytes(),
        b"\n",
        b"\r\n",
        b"\r",
        b">From x",
        b">>From y",
        b"From ",
        b"Content-Length: 5\n",
        b"Content-Length: 40\n",
        b"\0",
        b"Subject: s\n",
        b"\n\n",
        b"text",
        b"Content-Length: 99999999999999999999\n",
        b"\xc3",
    ];
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for _ in 0..3000 {
        let mut file = Vec::new();
        for _ in 0..30 {
            file.extend_from_slice(pieces[(next() % 16) as usize]);
        }
        let limits = Limits {
            max_line: 40,
            max_message: 200,
            max_messages: 5,
        };
        for format in ALL {
            let mut reader = Reader::new(format, limits.clone());
            let size = (next() % 7 + 1) as usize;
            for chunk in file.chunks(size) {
                let _ = reader.push(chunk);
            }
            let _ = reader.finish();
            while let Some(message) = reader.take_message() {
                let _ = message.mime(&kaimail::Limits::default());
            }
        }
    }
}

/// The message number in `MessageTooLarge` is the first one not settled:
/// pieces held under a length are not counted as messages (rc243 LOW 2).
#[test]
fn the_number_in_message_too_large_does_not_count_held_pieces() {
    let limits = Limits {
        max_message: 400,
        ..Limits::default()
    };
    let big = "x".repeat(500);
    // Nothing settled, three pieces held under a lying length, then one
    // too large: the file's first message is the one in trouble.
    let held = format!("{ENV_A}\nContent-Length: 99999\n\nx\n\n{ENV_B}\n\ny\n\n{ENV_B}\n\nz\n\n");
    let file = format!("{held}{ENV_B}\n\n{big}\n");
    assert_eq!(
        read(file.as_bytes(), Format::Mboxcl, limits.clone()).unwrap_err(),
        Error::MessageTooLarge { message: 1 }
    );
    // After one message settled, the next number.
    let file = format!("{ENV_A}\n\nfirst\n\n{held}{ENV_B}\n\n{big}\n");
    assert_eq!(
        read(file.as_bytes(), Format::Mboxcl, limits).unwrap_err(),
        Error::MessageTooLarge { message: 2 }
    );
}

/// A line cap past what an envelope length can hold is read as the most it
/// can (rc243 LOW 3): the reader works, whatever the limit says.
#[test]
fn a_huge_line_cap_is_clamped() {
    let limits = Limits {
        max_line: usize::MAX,
        ..Limits::default()
    };
    let file = format!("{ENV_A}\n\nhi\n\n{ENV_B}\n\nho\n");
    assert_eq!(
        read(file.as_bytes(), Format::Mboxo, limits).unwrap().len(),
        2
    );
}
