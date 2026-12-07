//! Review r317: the memory of reset streams, errors on idle streams, the codes
//! for skipped ids and pushes, dropped DATA given back, and the caller API.

mod common;
mod h2common;
use h2common::*;
use kaih2::frame;
use kaih2::{
    Code, Config, ConfigError, Connection, Event, Failure, Handling, Role, SendError, Settings,
    State,
};

const PROTO: Failure = Failure::Connection(Code::ProtocolError);
const CLOSED: Failure = Failure::Connection(Code::StreamClosed);

fn block(stream: u32, how: Handling) -> Event {
    Event::Block {
        stream,
        end_stream: false,
        promised: None,
        how,
    }
}

#[test]
fn cancelling_many_streams_does_not_kill_the_connection() {
    // 100 streams (the server's limit), 65 of them reset by us: the server's
    // frames for the first were in flight, and are dropped.
    let (_, mut c) = pair(defaults(), defaults());
    let ids: Vec<u32> = (0..100).map(|_| c.open(false).unwrap()).collect();
    for &id in &ids[..65] {
        c.send_rst(id).unwrap();
    }
    for &id in &ids[..65] {
        assert_eq!(
            feed(&mut c, &headers(id, false, true, b"\x88")),
            Ok(block(id, Handling::Discard)),
            "{id}"
        );
        assert_eq!(
            feed(&mut c, &data(id, b"x", false)),
            Ok(Event::Data {
                stream: id,
                len: 1,
                end_stream: false,
                discard: true
            })
        );
    }
    assert_eq!(c.take_unreturned(), 65);
}

#[test]
fn the_memory_of_resets_is_twice_the_stream_cap_and_evicts_the_oldest() {
    // A cap of 4 streams keeps 9 resets: the tenth pushes the first out.
    let cfg = Config {
        max_streams: 4,
        ..Config::default()
    };
    let mut s = Connection::new(Role::Server, cfg).unwrap();
    feed(&mut s, &settings_bytes(&[])).unwrap();
    let ids: Vec<u32> = (0..10).map(|i| 2 * i + 1).collect();
    for &id in &ids {
        feed(&mut s, &headers(id, false, true, b"\x82")).unwrap_or(block(id, Handling::Refuse));
        let _ = s.send_rst(id);
    }
    // The last nine are remembered, so frames for them are dropped...
    for &id in &ids[1..] {
        assert_eq!(
            feed(&mut s, &headers(id, false, true, b"\x82")),
            Ok(block(id, Handling::Discard)),
            "{id}"
        );
    }
    // ...and the first, forgotten, is the connection's STREAM_CLOSED.
    assert_eq!(feed(&mut s, &headers(1, false, true, b"\x82")), Err(CLOSED));
    // Under the default cap it takes far more than 64.
    let mut s = server();
    for i in 0..100u32 {
        feed(&mut s, &headers(2 * i + 1, false, true, b"\x82")).unwrap();
        s.send_rst(2 * i + 1).unwrap();
    }
    assert_eq!(
        feed(&mut s, &headers(1, false, true, b"\x82")),
        Ok(block(1, Handling::Discard))
    );
}

#[test]
fn a_server_cancelling_a_batch_of_requests_keeps_the_connection() {
    let mut s = server();
    for i in 0..100u32 {
        feed(&mut s, &headers(2 * i + 1, false, true, b"\x82")).unwrap();
    }
    for i in 0..100u32 {
        s.send_rst(2 * i + 1).unwrap();
    }
    for i in 0..100u32 {
        let id = 2 * i + 1;
        assert_eq!(
            feed(&mut s, &data(id, b"late", false)),
            Ok(Event::Data {
                stream: id,
                len: 4,
                end_stream: false,
                discard: true
            })
        );
    }
    assert_eq!(s.take_unreturned(), 400);
    assert_eq!(s.take_unreturned(), 0);
}

#[test]
fn errors_on_idle_streams_are_never_a_reset() {
    // WINDOW_UPDATE of 0 on an idle stream: the connection's error (5.1).
    let mut s = server();
    let b = window_update(7, 0);
    assert_eq!(feed(&mut s, &b), Err(PROTO));
    // A bad PRIORITY on an idle stream is dropped.
    let mut s = server();
    assert_eq!(feed(&mut s, &raw(2, 0, 7, &[0; 4])), Ok(Event::Ignored));
    assert_eq!(
        feed(&mut s, &raw(2, 0, 7, &[0, 0, 0, 7, 1])),
        Ok(Event::Ignored)
    );
    // On a stream that exists, they are the stream's.
    feed(&mut s, &headers(7, false, true, b"\x82")).unwrap();
    assert_eq!(
        feed(&mut s, &window_update(7, 0)),
        Err(Failure::Stream(7, Code::ProtocolError))
    );
}

#[test]
fn a_skipped_id_is_unexpected_and_a_finished_stream_is_closed() {
    let mut s = server();
    feed(&mut s, &headers(5, false, true, b"\x82")).unwrap();
    for id in [1, 3] {
        assert_eq!(
            feed(&mut s, &headers(id, false, true, b"\x82")),
            Err(PROTO),
            "{id}"
        );
    }
    let mut s = server();
    feed(&mut s, &headers(1, true, true, b"\x82")).unwrap();
    s.send_headers(1, true).unwrap();
    assert_eq!(feed(&mut s, &headers(1, false, true, b"\x82")), Err(CLOSED));
    assert_eq!(feed(&mut s, &data(1, b"x", false)), Err(CLOSED));
    // Skipped ids by a push: the promised ones in between.
    let mut c = client_push();
    let id = c.open(true).unwrap();
    let mut v = vec![];
    frame::write_push_promise(&mut v, id, 6, b"\x82", true, None);
    feed(&mut c, &v).unwrap();
    assert_eq!(c.state(2), State::Closed);
    assert_eq!(c.last_peer_stream(), 6);
}

#[test]
fn push_promise_on_the_wrong_associated_stream_is_a_protocol_error() {
    let push = |assoc: u32, p: u32| {
        let mut v = vec![];
        frame::write_push_promise(&mut v, assoc, p, b"\x82", true, None);
        v
    };
    // Closed (and not reset by us).
    let mut c = client_push();
    let id = c.open(true).unwrap();
    feed(&mut c, &rst(id)).unwrap();
    assert_eq!(feed(&mut c, &push(id, 2)), Err(PROTO));
    // Half-closed (remote): the server has already finished that stream.
    let mut c = client_push();
    let id = c.open(true).unwrap();
    feed(&mut c, &headers(id, true, true, b"\x88")).unwrap_or(block(id, Handling::Deliver));
    assert_eq!(c.state(id), State::Closed);
    let mut c = client_push();
    let id = c.open(false).unwrap();
    feed(&mut c, &headers(id, true, true, b"\x88")).unwrap();
    assert_eq!(c.state(id), State::HalfClosedRemote);
    assert_eq!(feed(&mut c, &push(id, 2)), Err(PROTO));
}

#[test]
fn a_refused_push_names_the_promised_stream() {
    let local = Settings {
        enable_push: true,
        max_concurrent_streams: Some(1),
        ..defaults()
    };
    let mut c = Connection::new(
        Role::Client,
        Config {
            local,
            ..Config::default()
        },
    )
    .unwrap();
    c.initial_settings();
    feed(&mut c, &settings_bytes(&[])).unwrap();
    feed(&mut c, &ack_bytes()).unwrap();
    let id = c.open(true).unwrap();
    let push = |p: u32| {
        let mut v = vec![];
        frame::write_push_promise(&mut v, id, p, b"\x82", true, None);
        v
    };
    // One reservation fits, the second is over the cap.
    let e = feed(&mut c, &push(2)).unwrap();
    assert_eq!(e.refused(), None);
    let e = feed(&mut c, &push(4)).unwrap();
    assert_eq!(
        e,
        Event::Block {
            stream: id,
            end_stream: false,
            promised: Some(4),
            how: Handling::Refuse
        }
    );
    assert_eq!(e.refused(), Some(4));
    // A push on a stream we reset is refused too, naming the promised one.
    let mut c = client_push();
    let id = c.open(false).unwrap();
    c.send_rst(id).unwrap();
    let mut v = vec![];
    frame::write_push_promise(&mut v, id, 2, b"\x82", true, None);
    let e = feed(&mut c, &v).unwrap();
    assert_eq!(e.refused(), Some(2));
    assert_eq!(c.state(2), State::Closed);
    // A new stream over the limit names itself.
    let local = Settings {
        max_concurrent_streams: Some(1),
        ..defaults()
    };
    let (mut s, _) = pair(local, defaults());
    feed(&mut s, &headers(1, false, true, b"\x82")).unwrap();
    assert_eq!(
        feed(&mut s, &headers(3, false, true, b"\x82"))
            .unwrap()
            .refused(),
        Some(3)
    );
}

#[test]
fn headers_on_a_half_closed_remote_stream_end_the_connection() {
    let mut s = server();
    feed(&mut s, &headers(1, true, true, b"\x82")).unwrap();
    assert_eq!(s.state(1), State::HalfClosedRemote);
    assert_eq!(feed(&mut s, &headers(1, true, true, b"\x82")), Err(CLOSED));
}

#[test]
fn dropped_data_is_collected_to_give_back() {
    // Data on a half-closed (remote) stream: the stream's error, and its
    // octets are counted for the connection.
    let mut s = server();
    feed(&mut s, &headers(1, true, true, b"\x82")).unwrap();
    assert_eq!(
        feed(&mut s, &data(1, &[0; 300], false)),
        Err(Failure::Stream(1, Code::StreamClosed))
    );
    assert_eq!(s.recv_window(0), Some(65_535 - 300));
    assert_eq!(s.take_unreturned(), 300);
    s.grant(0, 300).unwrap();
    assert_eq!(s.recv_window(0), Some(65_535));
    // A stream window overflow likewise.
    let mut s = server();
    s.grant(0, 100_000).unwrap();
    feed(&mut s, &headers(1, false, true, b"\x82")).unwrap();
    for _ in 0..3 {
        feed(&mut s, &data(1, &[0; 16_384], false)).unwrap();
    }
    feed(&mut s, &data(1, &[0; 16_383], false)).unwrap();
    assert!(feed(&mut s, &data(1, &[0; 10], false)).is_err());
    assert_eq!(s.take_unreturned(), 10);
}

#[test]
fn configs_are_range_checked_and_clients_default_to_no_push() {
    let bad = |f: fn(&mut Settings)| {
        let mut local = defaults();
        f(&mut local);
        Connection::new(
            Role::Server,
            Config {
                local,
                ..Config::default()
            },
        )
        .err()
    };
    assert_eq!(
        bad(|s| s.max_frame_size = 16_383),
        Some(ConfigError::MaxFrameSize)
    );
    assert_eq!(
        bad(|s| s.max_frame_size = 1 << 24),
        Some(ConfigError::MaxFrameSize)
    );
    assert_eq!(
        bad(|s| s.max_frame_size = 0),
        Some(ConfigError::MaxFrameSize)
    );
    assert_eq!(
        bad(|s| s.initial_window_size = 1 << 31),
        Some(ConfigError::InitialWindowSize)
    );
    assert_eq!(bad(|s| s.max_frame_size = 16_384), None);
    assert_eq!(bad(|s| s.initial_window_size = (1 << 31) - 1), None);
    assert!(!Config::default().local.enable_push);
    // A client with the default refuses a push at once, and its SETTINGS says
    // so (a server may only send 0 too).
    let mut c = Connection::new(Role::Client, Config::default()).unwrap();
    assert_eq!(c.initial_settings()[0], (2, 0));
    feed(&mut c, &settings_bytes(&[])).unwrap();
    feed(&mut c, &ack_bytes()).unwrap();
    let id = c.open(true).unwrap();
    let mut v = vec![];
    frame::write_push_promise(&mut v, id, 2, b"\x82", true, None);
    assert_eq!(feed(&mut c, &v), Err(PROTO));
}

#[test]
fn our_own_window_overflow_is_not_the_peers_fault() {
    // We acknowledge-apply a bigger initial window: a stream whose receive
    // window would pass 2^31-1 is our bug, an InternalError.
    let (mut s, _) = pair(defaults(), defaults());
    feed(&mut s, &headers(1, false, true, b"\x82")).unwrap();
    s.grant(1, 0x7FFF_FFFF - 65_535).unwrap();
    let big = Settings {
        initial_window_size: 65_536,
        ..defaults()
    };
    s.send_settings(big).unwrap();
    assert_eq!(
        feed(&mut s, &ack_bytes()),
        Err(Failure::Connection(Code::InternalError))
    );
}

#[test]
fn last_peer_stream_and_send_rst() {
    let mut s = server();
    assert_eq!(s.last_peer_stream(), 0);
    feed(&mut s, &headers(5, false, true, b"\x82")).unwrap();
    assert_eq!(s.last_peer_stream(), 5);
    assert_eq!(s.send_rst(0), Err(SendError::BadState));
    assert_eq!(s.send_rst(3), Err(SendError::NoStream));
    assert_eq!(s.send_rst(9), Err(SendError::BadState));
    assert_eq!(s.send_rst(5), Ok(()));
}
