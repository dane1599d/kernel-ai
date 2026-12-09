//! Each mbox variant, built here, read to its messages and through
//! kaimail's MIME reader.

use kaimbox::{Format, Limits, Message, Reader, read};

const ENV_A: &str = "From alice@a.example Fri Jul  8 12:08:34 2011";
const ENV_B: &str = "From bob@b.example Sat Jul  9 09:00:00 2011";
const ENV_X: &str = "From x@x.example Sun Jul 10 10:00 2011";

fn bodies(messages: &[Message]) -> Vec<String> {
    messages
        .iter()
        .map(|m| String::from_utf8(m.bytes.clone()).unwrap())
        .collect()
}

fn subject(message: &Message) -> String {
    let part = message.mime(&kaimail::Limits::default()).unwrap();
    part.headers.get("subject").unwrap_or("").to_string()
}

#[test]
fn mboxo_takes_one_quote_off_from_lines() {
    let file = format!(
        "{ENV_A}\nSubject: one\n\nHi\n>From here on\n>>From there\n\n{ENV_B}\nSubject: two\n\nBye\n\n"
    );
    let messages = read(file.as_bytes(), Format::Mboxo, Limits::default()).unwrap();
    assert_eq!(
        bodies(&messages),
        [
            "Subject: one\n\nHi\nFrom here on\n>>From there\n",
            "Subject: two\n\nBye\n",
        ]
    );
    assert_eq!(
        messages[0].envelope,
        b"alice@a.example Fri Jul  8 12:08:34 2011"
    );
    assert_eq!(subject(&messages[0]), "one");
    assert_eq!(subject(&messages[1]), "two");
    assert!(messages.iter().all(|m| !m.by_length));
}

#[test]
fn mboxrd_takes_one_quote_off_every_quoted_from_line() {
    let file = format!("{ENV_A}\nSubject: rd\n\n>From a\n>>From b\n>>>From c\n> From d\n");
    let messages = read(file.as_bytes(), Format::Mboxrd, Limits::default()).unwrap();
    assert_eq!(
        bodies(&messages),
        ["Subject: rd\n\nFrom a\n>From b\n>>From c\n> From d\n"]
    );
}

/// A body holding an unquoted envelope line after a blank line: the From
/// rule splits there, and an agreeing Content-Length joins it back.
fn counted(quoted_line: &str) -> (String, String) {
    let body = format!("line one\n\n{ENV_X}\n{quoted_line}\n");
    let file = format!(
        "{ENV_A}\nSubject: one\nContent-Length: {}\n\n{body}\n{ENV_B}\nSubject: two\n\ntwo\n",
        body.len()
    );
    (file, body)
}

#[test]
fn mboxcl2_uses_an_agreeing_content_length_and_unquotes_nothing() {
    let (file, body) = counted(">From kept");
    let messages = read(file.as_bytes(), Format::Mboxcl2, Limits::default()).unwrap();
    assert_eq!(messages.len(), 2);
    assert!(messages[0].by_length && !messages[1].by_length);
    let first = String::from_utf8(messages[0].bytes.clone()).unwrap();
    assert!(first.ends_with(&format!("\n\n{body}")), "{first:?}");
    assert_eq!(subject(&messages[0]), "one");
    assert_eq!(subject(&messages[1]), "two");
}

#[test]
fn mboxcl_uses_the_length_and_unquotes_as_mboxo() {
    let (file, _) = counted(">From unquoted");
    let messages = read(file.as_bytes(), Format::Mboxcl, Limits::default()).unwrap();
    assert_eq!(messages.len(), 2);
    assert!(messages[0].by_length);
    let first = String::from_utf8(messages[0].bytes.clone()).unwrap();
    assert!(
        first.ends_with(&format!("{ENV_X}\nFrom unquoted\n")),
        "{first:?}"
    );
}

/// Without a length format, the same file splits at the envelope line.
#[test]
fn mboxo_and_mboxrd_ignore_content_length() {
    let (file, _) = counted("tail");
    for format in [Format::Mboxo, Format::Mboxrd] {
        let messages = read(file.as_bytes(), format, Limits::default()).unwrap();
        assert_eq!(messages.len(), 3, "{format:?}");
        assert_eq!(messages[1].envelope, &ENV_X.as_bytes()[5..]);
    }
}

#[test]
fn crlf_and_lf_may_be_mixed() {
    let file = format!(
        "\r\n{ENV_A}\r\nSubject: crlf\r\n\r\nbody\r\nmore\n\r\n{ENV_B}\nSubject: lf\n\nx\r\n"
    );
    let messages = read(file.as_bytes(), Format::Mboxrd, Limits::default()).unwrap();
    assert_eq!(
        bodies(&messages),
        ["Subject: crlf\n\nbody\nmore\n", "Subject: lf\n\nx\n"]
    );
    // A lone CR is no line end.
    let file = format!("{ENV_A}\nSubject: a\rb\n\nx\n");
    let messages = read(file.as_bytes(), Format::Mboxrd, Limits::default()).unwrap();
    assert_eq!(bodies(&messages), ["Subject: a\rb\n\nx\n"]);
}

/// A Content-Length counts CRLF line ends as two bytes, as written.
#[test]
fn content_length_counts_bytes_as_written() {
    let body = format!("a\r\n\r\n{ENV_X}\r\nb\r\n");
    let file = format!(
        "{ENV_A}\r\nContent-Length: {}\r\n\r\n{body}\r\n{ENV_B}\r\n\r\nz\r\n",
        body.len()
    );
    let messages = read(file.as_bytes(), Format::Mboxcl2, Limits::default()).unwrap();
    assert_eq!(messages.len(), 2);
    assert!(messages[0].by_length);
}

/// Fed a byte at a time, the reader gives what one read gives.
#[test]
fn chunks_of_any_size_read_alike() {
    let (file, _) = counted(">From q");
    for format in [
        Format::Mboxo,
        Format::Mboxrd,
        Format::Mboxcl,
        Format::Mboxcl2,
    ] {
        let whole = read(file.as_bytes(), format, Limits::default()).unwrap();
        for size in [1, 2, 3, 7, 64] {
            let mut reader = Reader::new(format, Limits::default());
            let mut got = Vec::new();
            for chunk in file.as_bytes().chunks(size) {
                reader.push(chunk).unwrap();
                got.extend(std::iter::from_fn(|| reader.take_message()));
            }
            reader.finish().unwrap();
            got.extend(std::iter::from_fn(|| reader.take_message()));
            assert_eq!(got, whole, "{format:?} {size}");
        }
    }
}

#[test]
fn an_empty_body_and_an_empty_file_read() {
    let file = format!("{ENV_A}\nSubject: empty\n\n{ENV_B}\nSubject: next\n\nx\n");
    let messages = read(file.as_bytes(), Format::Mboxrd, Limits::default()).unwrap();
    assert_eq!(
        bodies(&messages),
        ["Subject: empty\n", "Subject: next\n\nx\n"]
    );
    assert_eq!(subject(&messages[0]), "empty");
    assert!(
        read(b"", Format::Mboxrd, Limits::default())
            .unwrap()
            .is_empty()
    );
    assert!(
        read(b"\n\r\n", Format::Mboxrd, Limits::default())
            .unwrap()
            .is_empty()
    );
}
