//! Helpers for the HTTP/2 tests: frames from bytes, and a connected pair.
#![allow(dead_code)]

use kaih2::frame::{self, Frame};
use kaih2::{Config, Connection, Event, Failure, Role, Settings};

/// Build raw frame bytes: length, type, flags, stream, payload.
pub fn raw(ty: u8, flags: u8, stream: u32, payload: &[u8]) -> Vec<u8> {
    let mut v = (payload.len() as u32).to_be_bytes()[1..].to_vec();
    v.push(ty);
    v.push(flags);
    v.extend_from_slice(&stream.to_be_bytes());
    v.extend_from_slice(payload);
    v
}

/// Decode exactly one frame (the buffer holds just it) and give it to `c`.
pub fn feed(c: &mut Connection, bytes: &[u8]) -> Result<Event, Failure> {
    let max = c.max_recv_frame();
    let (f, n) = frame::decode(bytes, max)?.expect("a whole frame");
    assert_eq!(n, bytes.len());
    c.recv(&f)
}

pub fn feed_frame(c: &mut Connection, f: &Frame<'_>) -> Result<Event, Failure> {
    c.recv(f)
}

pub fn settings_bytes(entries: &[(u16, u32)]) -> Vec<u8> {
    let mut v = vec![];
    frame::write_settings(&mut v, entries);
    v
}

pub fn ack_bytes() -> Vec<u8> {
    let mut v = vec![];
    frame::write_settings_ack(&mut v);
    v
}

/// A server and a client that have exchanged their SETTINGS and the
/// acknowledgements. The server's local settings are `server`, the client's
/// `client`.
pub fn pair(server: Settings, client: Settings) -> (Connection, Connection) {
    let cfg = |local| Config {
        local,
        ..Config::default()
    };
    let mut s = Connection::new(Role::Server, cfg(server)).unwrap();
    let mut c = Connection::new(Role::Client, cfg(client)).unwrap();
    let se = s.initial_settings();
    let ce = c.initial_settings();
    assert_eq!(feed(&mut c, &settings_bytes(&se)), Ok(Event::Settings));
    assert_eq!(feed(&mut s, &settings_bytes(&ce)), Ok(Event::Settings));
    assert!(matches!(
        feed(&mut c, &ack_bytes()),
        Ok(Event::SettingsAck(_))
    ));
    assert!(matches!(
        feed(&mut s, &ack_bytes()),
        Ok(Event::SettingsAck(_))
    ));
    (s, c)
}

pub fn defaults() -> Settings {
    Config::default().local
}

/// A server that has received the client's SETTINGS (so frames may follow).
pub fn server() -> Connection {
    let mut s = Connection::new(Role::Server, Config::default()).unwrap();
    assert_eq!(feed(&mut s, &settings_bytes(&[])), Ok(Event::Settings));
    s
}

/// A client that has received the server's SETTINGS.
/// Settings that accept server push (the default refuses it).
pub fn push_on() -> Settings {
    Settings {
        enable_push: true,
        ..defaults()
    }
}

/// A client that accepts push, with its own settings acknowledged.
pub fn client_push() -> Connection {
    let cfg = Config {
        local: push_on(),
        ..Config::default()
    };
    let mut c = Connection::new(Role::Client, cfg).unwrap();
    c.initial_settings();
    assert_eq!(feed(&mut c, &settings_bytes(&[])), Ok(Event::Settings));
    assert!(matches!(
        feed(&mut c, &ack_bytes()),
        Ok(Event::SettingsAck(_))
    ));
    c
}

pub fn client() -> Connection {
    let mut c = Connection::new(Role::Client, Config::default()).unwrap();
    assert_eq!(feed(&mut c, &settings_bytes(&[])), Ok(Event::Settings));
    c
}

pub fn headers(stream: u32, end_stream: bool, end_headers: bool, frag: &[u8]) -> Vec<u8> {
    let mut v = vec![];
    frame::write_headers(&mut v, stream, frag, end_stream, end_headers, None, None);
    v
}

pub fn data(stream: u32, d: &[u8], end: bool) -> Vec<u8> {
    let mut v = vec![];
    frame::write_data(&mut v, stream, d, end, None);
    v
}

pub fn window_update(stream: u32, inc: u32) -> Vec<u8> {
    let mut v = vec![];
    frame::write_window_update(&mut v, stream, inc);
    v
}

pub fn rst(stream: u32) -> Vec<u8> {
    let mut v = vec![];
    frame::write_rst_stream(&mut v, stream, kaih2::Code::Cancel);
    v
}

pub fn continuation(stream: u32, end: bool, frag: &[u8]) -> Vec<u8> {
    raw(
        frame::CONTINUATION,
        if end { frame::END_HEADERS } else { 0 },
        stream,
        frag,
    )
}
