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
