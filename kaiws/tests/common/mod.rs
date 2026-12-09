//! Shared helpers: hex, and reading a whole stream into owned events.
#![allow(dead_code)]

use kaiws::{Config, Event, Failure, Kind, Role, Session};

pub fn hex(s: &str) -> Vec<u8> {
    let s: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    assert!(s.len().is_multiple_of(2));
    s.chunks(2)
        .map(|p| u8::from_str_radix(core::str::from_utf8(p).unwrap(), 16).unwrap())
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ev {
    Message(Kind, Vec<u8>),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    Close(Option<u16>, String),
}

pub fn own(e: Event<'_>) -> Ev {
    match e {
        Event::Message { kind, data } => Ev::Message(kind, data.to_vec()),
        Event::Ping(d) => Ev::Ping(d.to_vec()),
        Event::Pong(d) => Ev::Pong(d.to_vec()),
        Event::Close { code, reason } => Ev::Close(code, reason.into()),
    }
}

/// Feeds `stream` in pieces of `chunk` octets; the events, or the failure
/// (with the events before it).
pub fn run(s: &mut Session, stream: &[u8], chunk: usize) -> (Vec<Ev>, Option<Failure>) {
    let mut evs = vec![];
    for piece in stream.chunks(chunk) {
        let mut rest = piece;
        while !rest.is_empty() {
            match s.recv(rest) {
                Ok((n, e)) => {
                    assert!(n > 0 || e.is_some(), "no progress");
                    rest = &rest[n..];
                    evs.extend(e.map(own));
                }
                Err(f) => return (evs, Some(f)),
            }
        }
    }
    (evs, None)
}

pub fn client() -> Session {
    Session::new(Role::Client, Config::default())
}

pub fn server() -> Session {
    Session::new(Role::Server, Config::default())
}

pub fn with_cap(role: Role, max_message: usize) -> Session {
    Session::new(
        role,
        Config {
            max_message,
            ..Config::default()
        },
    )
}

/// The failure code of a stream, which must fail.
pub fn fails(role: Role, stream: &[u8]) -> Failure {
    let mut s = Session::new(role, Config::default());
    // Whole, and one octet at a time: the same answer.
    let a = run(&mut s, stream, stream.len().max(1))
        .1
        .expect("must fail");
    let mut s = Session::new(role, Config::default());
    let b = run(&mut s, stream, 1).1.expect("must fail");
    assert_eq!(a, b);
    a
}

pub const K: [u8; 4] = [0x37, 0xfa, 0x21, 0x3d];
