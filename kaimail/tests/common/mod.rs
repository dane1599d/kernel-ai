#![allow(dead_code)]
//! Scripted servers: a transcript the mock sends, and what the client sends.

use kaimail::imap::{Config, Imap, Response};
use kaimail::smtp::{Event, Smtp};

pub fn imap(secure: bool) -> Imap {
    Imap::new(Config::new(secure))
}

/// All responses the client has ready.
pub fn drain(c: &mut Imap) -> Vec<Response> {
    std::iter::from_fn(|| c.poll()).collect()
}

pub fn sent(c: &mut Imap) -> String {
    String::from_utf8(c.take_output()).unwrap()
}

/// Feed the server's side in the pieces given (to try every split).
pub fn serve(c: &mut Imap, wire: &str) -> Vec<Response> {
    c.feed(wire.as_bytes()).unwrap();
    drain(c)
}

/// A client greeted and logged in (on a protected channel).
pub fn logged_in() -> Imap {
    let mut c = imap(true);
    serve(
        &mut c,
        "* OK [CAPABILITY IMAP4rev2 AUTH=PLAIN SASL-IR IDLE] ready\r\n",
    );
    c.login(&kaimail::Credentials::new(b"u", b"p")).unwrap();
    c.take_output();
    serve(&mut c, "k0001 OK [CAPABILITY IMAP4rev2 IDLE] done\r\n");
    c
}

pub fn smtp(secure: bool) -> Smtp {
    Smtp::new(kaimail::smtp::Config::new(secure, "client.example")).unwrap()
}

pub fn smtp_sent(c: &mut Smtp) -> String {
    String::from_utf8(c.take_output()).unwrap()
}

pub fn smtp_events(c: &mut Smtp) -> Vec<Event> {
    std::iter::from_fn(|| c.poll()).collect()
}

/// A greeted, ready SMTP client with these EHLO lines after the first.
pub fn smtp_ready(secure: bool, ehlo: &[&str]) -> Smtp {
    let mut c = smtp(secure);
    c.feed(b"220 mx.example ESMTP\r\n").unwrap();
    assert_eq!(smtp_sent(&mut c), "EHLO client.example\r\n");
    let mut wire = String::from("250-mx.example greets client.example\r\n");
    for (i, l) in ehlo.iter().enumerate() {
        let sep = if i + 1 == ehlo.len() { ' ' } else { '-' };
        wire.push_str(&format!("250{sep}{l}\r\n"));
    }
    if ehlo.is_empty() {
        wire = String::from("250 mx.example greets client.example\r\n");
    }
    c.feed(wire.as_bytes()).unwrap();
    smtp_events(&mut c);
    c
}
