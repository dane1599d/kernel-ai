//! Hostile frames: each is the RFC's named connection or stream error, never a
//! panic, and the state it leaves is the one the RFC says.

mod common;
mod h2common;
use h2common::*;
use kaih2::frame::{self, Frame};
use kaih2::{Code, Config, Connection, Event, Failure, Handling, Role, Settings, State};

const PROTO: Failure = Failure::Connection(Code::ProtocolError);
const SIZE: Failure = Failure::Connection(Code::FrameSizeError);
const FLOW: Failure = Failure::Connection(Code::FlowControlError);
const CLOSED: Failure = Failure::Connection(Code::StreamClosed);
const CALM: Failure = Failure::Connection(Code::EnhanceYourCalm);

fn dec(bytes: &[u8]) -> Result<Option<(Frame<'_>, usize)>, Failure> {
    frame::decode(bytes, 16_384)
}

#[test]
fn a_length_over_max_frame_size_is_refused_from_the_header_alone() {
    // The payload has not arrived; the error does not wait for it.
    let h = [0x00, 0x40, 0x01, 0x00, 0x00, 0, 0, 0, 1];
    assert_eq!(dec(&h), Err(SIZE));
    // 16,384 is the most by default, and needs its payload.
    let ok = [0x00, 0x40, 0x00, 0x00, 0x00, 0, 0, 0, 1];
    assert_eq!(dec(&ok), Ok(None));
    // 2^24-1 against a limit of 100, and the limit's own edge.
    let big = [0xFF, 0xFF, 0xFF, 0x00, 0x00, 0, 0, 0, 1];
    assert_eq!(frame::decode(&big, 100), Err(SIZE));
    assert_eq!(
        frame::peek(&raw(0, 0, 1, &[0; 100]), 100)
            .unwrap()
            .unwrap()
            .len,
        100
    );
    assert_eq!(frame::peek(&raw(0, 0, 1, &[0; 101]), 100), Err(SIZE));
    // A connection applies its own, acknowledged limit.
    let mut c = server();
    assert_eq!(c.max_recv_frame(), 16_384);
    // Any type, including one this crate does not know.
    for ty in [0u8, 1, 4, 6, 9, 0x77] {
        assert_eq!(
            frame::peek(&[0, 0x40, 1, ty, 0, 0, 0, 0, 1], 16_384),
            Err(SIZE)
        );
    }
    let _ = &mut c;
}

#[test]
fn padding_at_or_past_the_payload_is_a_protocol_error() {
    // DATA: pad length 5 in a payload of 5 (the pad length octet and four).
    assert_eq!(dec(&raw(0, 8, 1, &[5, 1, 2, 3, 4])), Err(PROTO));
    // 4 pad octets is the whole rest: an empty body.
    let b = raw(0, 8, 1, &[4, 0, 0, 0, 0]);
    let (f, _) = dec(&b).unwrap().unwrap();
    assert_eq!(
        f,
        Frame::Data {
            stream: 1,
            end_stream: false,
            data: &[],
            flow_len: 5
        }
    );
    // A pad length of 255 with nothing, and with some.
    assert_eq!(dec(&raw(0, 8, 1, &[255])), Err(PROTO));
    assert_eq!(dec(&raw(0, 8, 1, &[255, 0, 0])), Err(PROTO));
    // PADDED and no payload at all cannot hold the pad length.
    assert_eq!(dec(&raw(0, 8, 1, &[])), Err(SIZE));
    assert_eq!(dec(&raw(1, 8 | 4, 1, &[])), Err(SIZE));
    // HEADERS and PUSH_PROMISE.
    assert_eq!(dec(&raw(1, 8 | 4, 1, &[4, 0x82, 0, 0])), Err(PROTO));
    assert_eq!(dec(&raw(5, 8 | 4, 1, &[9, 0, 0, 0, 2, 0x82])), Err(PROTO));
    // Padding that eats the priority fields or the promised id is the
    // PROTOCOL_ERROR; a payload too short for them is a FRAME_SIZE_ERROR.
    assert_eq!(
        dec(&raw(1, 8 | 0x20, 1, &[4, 0, 0, 0, 3, 9, 0, 0])),
        Err(PROTO)
    );
    assert_eq!(dec(&raw(5, 8 | 4, 1, &[2, 0, 0, 0, 2])), Err(PROTO));
    assert_eq!(dec(&raw(1, 8 | 0x20, 1, &[0, 1, 2])), Err(SIZE));
    assert_eq!(dec(&raw(5, 8 | 4, 1, &[0, 0, 0])), Err(SIZE));
    // The same padding in the very frame where it is fine.
    assert!(dec(&raw(1, 8 | 4, 1, &[2, 0x82, 0, 0])).unwrap().is_some());
}

#[test]
fn fields_too_small_for_the_frame_are_frame_size_errors() {
    assert_eq!(dec(&raw(1, 0x20, 1, &[0, 0, 0, 3])), Err(SIZE)); // priority cut
    assert_eq!(dec(&raw(5, 4, 1, &[0, 0, 2])), Err(SIZE)); // promised id cut
    assert_eq!(dec(&raw(7, 0, 0, &[0; 7])), Err(SIZE)); // GOAWAY under 8
    assert_eq!(dec(&raw(5, 4, 1, &[0, 0, 0, 0])), PROTO.into_err()); // promise of 0
}

trait IntoErr {
    fn into_err(self) -> Result<Option<(Frame<'static>, usize)>, Failure>;
}
impl IntoErr for Failure {
    fn into_err(self) -> Result<Option<(Frame<'static>, usize)>, Failure> {
        Err(self)
    }
}

#[test]
fn a_ping_that_is_not_eight_octets_is_a_frame_size_error() {
    for n in [0usize, 1, 7, 9, 16, 100] {
        assert_eq!(dec(&raw(6, 0, 0, &vec![0; n])), Err(SIZE), "{n}");
        assert_eq!(dec(&raw(6, 1, 0, &vec![0; n])), Err(SIZE), "{n} ack");
    }
    assert_eq!(dec(&raw(6, 0, 1, &[0; 8])), Err(PROTO)); // on a stream
}

#[test]
fn rst_stream_priority_and_window_update_with_bad_lengths() {
    for n in [0usize, 1, 3, 5, 8] {
        assert_eq!(dec(&raw(3, 0, 1, &vec![0; n])), Err(SIZE), "rst {n}");
        assert_eq!(dec(&raw(8, 0, 1, &vec![1; n])), Err(SIZE), "wu {n}");
    }
    assert_eq!(dec(&raw(3, 0, 0, &[0; 4])), Err(PROTO));
    // PRIORITY of the wrong length is a stream error: the frame is consumed.
    for n in [0usize, 4, 6, 40] {
        let b = raw(2, 0, 3, &vec![0; n]);
        let (f, used) = dec(&b).unwrap().unwrap();
        assert_eq!(used, b.len());
        assert_eq!(
            f,
            Frame::Invalid {
                ty: 2,
                stream: 3,
                code: Code::FrameSizeError
            },
            "{n}"
        );
        // On an idle stream no RST may follow: it is dropped. On a stream
        // that exists it is the stream's error.
        let mut s = server();
        assert_eq!(s.recv(&f), Ok(Event::Ignored));
        feed(&mut s, &headers(3, false, true, b"\x82")).unwrap();
        assert_eq!(s.recv(&f), Err(Failure::Stream(3, Code::FrameSizeError)));
    }
    // A stream that depends on itself.
    let b = raw(2, 0, 3, &[0, 0, 0, 3, 7]);
    let (f, _) = dec(&b).unwrap().unwrap();
    let mut s = server();
    assert_eq!(s.recv(&f), Ok(Event::Ignored), "idle: no RST may follow");
    feed(&mut s, &headers(3, false, true, b"\x82")).unwrap();
    assert_eq!(s.recv(&f), Err(Failure::Stream(3, Code::ProtocolError)));
    // PRIORITY on stream 0.
    assert_eq!(dec(&raw(2, 0, 0, &[0; 5])), Err(PROTO));
}

#[test]
fn settings_with_bad_values_or_shapes() {
    let st = |id: u16, v: u32| {
        let mut p = id.to_be_bytes().to_vec();
        p.extend_from_slice(&v.to_be_bytes());
        raw(4, 0, 0, &p)
    };
    assert_eq!(dec(&st(2, 2)), Err(PROTO)); // ENABLE_PUSH
    assert_eq!(dec(&st(2, u32::MAX)), Err(PROTO));
    assert_eq!(dec(&st(4, 1 << 31)), Err(FLOW)); // INITIAL_WINDOW_SIZE
    assert_eq!(dec(&st(4, u32::MAX)), Err(FLOW));
    assert_eq!(dec(&st(5, 16_383)), Err(PROTO)); // MAX_FRAME_SIZE
    assert_eq!(dec(&st(5, 1 << 24)), Err(PROTO));
    assert_eq!(dec(&st(5, 0)), Err(PROTO));
    for (id, v) in [
        (2, 0),
        (2, 1),
        (4, 0),
        (4, (1 << 31) - 1),
        (5, 16_384),
        (5, (1 << 24) - 1),
        (1, u32::MAX),
        (3, u32::MAX),
        (6, u32::MAX),
        (0, 7),
        (0x1234, 9),
    ] {
        assert!(dec(&st(id, v)).unwrap().is_some(), "{id}={v}");
    }
    // One bad entry among good ones.
    let mut p = vec![0, 1, 0, 0, 0, 5];
    p.extend_from_slice(&[0, 4, 0x80, 0, 0, 0]);
    assert_eq!(dec(&raw(4, 0, 0, &p)), Err(FLOW));
    // An ACK with a payload; a length that is not a multiple of 6; a stream.
    assert_eq!(dec(&raw(4, 1, 0, &[0; 6])), Err(SIZE));
    assert_eq!(dec(&raw(4, 1, 0, &[0])), Err(SIZE));
    for n in [1usize, 5, 7, 11, 13] {
        assert_eq!(dec(&raw(4, 0, 0, &vec![0; n])), Err(SIZE), "{n}");
    }
    assert_eq!(dec(&raw(4, 0, 1, &[])), Err(PROTO));
    // A client takes no ENABLE_PUSH of 1 from a server (and may from a client).
    let mut c = Connection::new(Role::Client, Config::default()).unwrap();
    assert_eq!(feed(&mut c, &st(2, 1)), Err(PROTO));
    let mut s = Connection::new(Role::Server, Config::default()).unwrap();
    assert_eq!(feed(&mut s, &st(2, 1)), Ok(Event::Settings));
    // An acknowledgement of nothing.
    let mut s = server();
    assert_eq!(feed(&mut s, &ack_bytes()), Err(PROTO));
}

#[test]
fn the_first_frame_must_be_a_settings() {
    for bytes in [
        data(1, b"x", false),
        headers(1, false, true, b"\x82"),
        ack_bytes(),
        window_update(0, 1),
        raw(6, 0, 0, &[0; 8]),
        raw(0x77, 0, 0, b"x"),
    ] {
        let mut s = Connection::new(Role::Server, Config::default()).unwrap();
        assert_eq!(feed(&mut s, &bytes), Err(PROTO));
    }
}

#[test]
fn window_updates_of_zero_and_past_the_maximum() {
    // Of 0: the connection's is a connection error, a stream's is its own.
    assert_eq!(dec(&window_update(0, 0)), Err(PROTO));
    let b = window_update(3, 0);
    let (f, _) = dec(&b).unwrap().unwrap();
    let mut s = server();
    feed(&mut s, &headers(3, false, true, b"\x82")).unwrap();
    assert_eq!(s.recv(&f), Err(Failure::Stream(3, Code::ProtocolError)));
    assert_eq!(s.state(3), State::Closed, "the stream error closed it");
    // The connection window, one past 2^31-1.
    let mut s = server();
    assert_eq!(
        feed(&mut s, &window_update(0, 0x7FFF_FFFF - 65_535)),
        Ok(Event::WindowUpdate {
            stream: 0,
            increment: 0x7FFF_FFFF - 65_535
        })
    );
    assert_eq!(s.send_window(0), Some(0x7FFF_FFFF));
    assert_eq!(feed(&mut s, &window_update(0, 1)), Err(FLOW));
    let mut s = server();
    assert_eq!(feed(&mut s, &window_update(0, 0x7FFF_FFFF)), Err(FLOW));
    // A stream's: a stream error, and the stream is gone.
    let mut s = server();
    feed(&mut s, &headers(1, false, true, b"\x82")).unwrap();
    assert_eq!(
        feed(&mut s, &window_update(1, 0x7FFF_FFFF)),
        Err(Failure::Stream(1, Code::FlowControlError))
    );
    assert_eq!(s.state(1), State::Closed);
    // Both together, and then it keeps working.
    assert_eq!(
        feed(&mut s, &window_update(0, 10)),
        Ok(Event::WindowUpdate {
            stream: 0,
            increment: 10
        })
    );
}

#[test]
fn an_initial_window_size_that_overflows_a_stream_window_is_a_connection_error() {
    let mut s = server();
    feed(&mut s, &headers(1, false, true, b"\x82")).unwrap();
    // The stream's window grows to 2^31-1; any bigger initial size then
    // overflows it.
    feed(&mut s, &window_update(1, 0x7FFF_FFFF - 65_535)).unwrap();
    assert_eq!(feed(&mut s, &settings_bytes(&[(4, 65_536)])), Err(FLOW));
    // Our own setting acknowledged: the receive windows move too.
    let (mut s, _) = pair(defaults(), defaults());
    feed(&mut s, &headers(1, false, true, b"\x82")).unwrap();
    let small = Settings {
        initial_window_size: 100,
        ..defaults()
    };
    let e = s.send_settings(small).unwrap();
    assert_eq!(e, [(2, 0), (3, 100), (4, 100)]);
    feed(&mut s, &ack_bytes()).unwrap();
    assert_eq!(s.recv_window(1), Some(100));
    // DATA beyond the shrunken window is the stream's flow control error.
    assert_eq!(
        feed(&mut s, &data(1, &[0; 101], false)),
        Err(Failure::Stream(1, Code::FlowControlError))
    );
}

#[test]
fn data_over_a_window_is_a_flow_control_error() {
    let mut s = server();
    feed(&mut s, &headers(1, false, true, b"\x82")).unwrap();
    // The stream window is 65,535: four full frames and a short one fit.
    for _ in 0..3 {
        feed(&mut s, &data(1, &[0; 16_384], false)).unwrap();
    }
    feed(&mut s, &data(1, &[0; 16_383], false)).unwrap();
    assert_eq!(s.recv_window(1), Some(0));
    // One more octet: the stream's error (the connection's is also empty, so
    // the connection's comes first).
    assert_eq!(feed(&mut s, &data(1, &[0], false)), Err(FLOW));
    // With the connection granted more, it is the stream's.
    let mut s = server();
    feed(&mut s, &headers(1, false, true, b"\x82")).unwrap();
    s.grant(0, 100_000).unwrap();
    for _ in 0..3 {
        feed(&mut s, &data(1, &[0; 16_384], false)).unwrap();
    }
    feed(&mut s, &data(1, &[0; 16_383], false)).unwrap();
    assert_eq!(
        feed(&mut s, &data(1, &[0], false)),
        Err(Failure::Stream(1, Code::FlowControlError))
    );
    // Padding counts: a 1-octet body with 100 of padding is 102 octets.
    let mut s = server();
    feed(&mut s, &headers(1, false, true, b"\x82")).unwrap();
    let mut v = vec![];
    frame::write_data(&mut v, 1, b"x", false, Some(100));
    assert_eq!(
        feed(&mut s, &v),
        Ok(Event::Data {
            stream: 1,
            len: 102,
            end_stream: false,
            discard: false
        })
    );
    assert_eq!(s.recv_window(0), Some(65_535 - 102));
}

#[test]
fn frames_on_idle_streams() {
    let mut s = server();
    assert_eq!(feed(&mut s, &data(1, b"x", false)), Err(PROTO));
    assert_eq!(feed(&mut s, &rst(1)), Err(PROTO));
    assert_eq!(feed(&mut s, &window_update(1, 5)), Err(PROTO));
    // An idle PRIORITY is allowed, and so is HEADERS (which opens it).
    let mut v = vec![];
    frame::write_priority(
        &mut v,
        9,
        frame::Priority {
            dependency: 1,
            exclusive: false,
            weight: 1,
        },
    );
    assert_eq!(feed(&mut s, &v), Ok(Event::Priority { stream: 9 }));
    assert_eq!(s.state(9), State::Idle);
    // Streams the server would open are idle for the peer to touch, too.
    assert_eq!(feed(&mut s, &data(2, b"x", false)), Err(PROTO));
    assert_eq!(feed(&mut s, &window_update(2, 1)), Err(PROTO));
    // A reserved stream takes only HEADERS, RST_STREAM and PRIORITY.
    let (_, mut c) = pair(defaults(), push_on());
    let id = c.open(true).unwrap();
    let mut v = vec![];
    frame::write_push_promise(&mut v, id, 2, b"\x82", true, None);
    feed(&mut c, &v).unwrap();
    assert_eq!(feed(&mut c, &data(2, b"x", false)), Err(PROTO));
    let (_, mut c) = pair(defaults(), push_on());
    let id = c.open(true).unwrap();
    feed(&mut c, &v_push(id)).unwrap();
    assert_eq!(feed(&mut c, &window_update(2, 1)), Err(PROTO));
}

fn v_push(assoc: u32) -> Vec<u8> {
    let mut v = vec![];
    frame::write_push_promise(&mut v, assoc, 2, b"\x82", true, None);
    v
}

#[test]
fn frames_on_closed_streams() {
    let (mut s, mut c) = pair(defaults(), defaults());
    let id = c.open(true).unwrap();
    feed(&mut s, &headers(id, true, true, b"\x82")).unwrap();
    assert_eq!(s.state(id), State::HalfClosedRemote);
    // Half-closed (remote): anything but WINDOW_UPDATE, PRIORITY and
    // RST_STREAM is the stream's STREAM_CLOSED.
    assert_eq!(
        feed(&mut s, &data(id, b"x", false)),
        Err(Failure::Stream(id, Code::StreamClosed))
    );
    // The stream error closed it. Now the stream is closed and was not reset
    // by us... but it was (the stream error is ours), so the rest is dropped.
    assert_eq!(s.state(id), State::Closed);
    // A stream that closed on its own: both ends done.
    let id2 = c.open(true).unwrap();
    feed(&mut s, &headers(id2, true, true, b"\x82")).unwrap();
    s.send_headers(id2, true).unwrap();
    assert_eq!(s.state(id2), State::Closed);
    assert_eq!(feed(&mut s, &data(id2, b"x", false)), Err(CLOSED));
    assert_eq!(
        feed(&mut s, &headers(id2, true, true, b"\x82")),
        Err(CLOSED)
    );
    assert_eq!(feed(&mut s, &continuation(id2, true, b"x")), Err(PROTO));
    assert_eq!(feed(&mut s, &window_update(id2, 1)), Ok(Event::Ignored));
    assert_eq!(feed(&mut s, &rst(id2)), Ok(Event::Ignored));
    let mut v = vec![];
    frame::write_priority(
        &mut v,
        id2,
        frame::Priority {
            dependency: 1,
            exclusive: false,
            weight: 1,
        },
    );
    assert_eq!(feed(&mut s, &v), Ok(Event::Priority { stream: id2 }));
}

#[test]
fn stream_ids_going_backwards_and_parity() {
    let mut s = server();
    feed(&mut s, &headers(5, false, true, b"\x82")).unwrap();
    // 3 was skipped, so it is closed (5.1.1), and using it is an unexpected
    // identifier: PROTOCOL_ERROR. A stream that really finished is
    // STREAM_CLOSED (see frames_on_closed_streams).
    assert_eq!(s.state(3), State::Closed);
    assert_eq!(feed(&mut s, &headers(3, false, true, b"\x82")), Err(PROTO));
    assert_eq!(
        feed(&mut s, &headers(5, false, true, b"\x82")),
        Ok(Event::Block {
            stream: 5,
            end_stream: false,
            promised: None,
            how: Handling::Deliver
        })
    );
    // The same id again after it closed.
    feed(&mut s, &rst(5)).unwrap();
    assert_eq!(feed(&mut s, &headers(5, false, true, b"\x82")), Err(CLOSED));
    // A server takes no even stream from a client.
    let mut s = server();
    assert_eq!(feed(&mut s, &headers(2, false, true, b"\x82")), Err(PROTO));
    // A client takes no HEADERS on a stream nobody opened, even or odd.
    let mut c = client();
    assert_eq!(feed(&mut c, &headers(2, false, true, b"\x82")), Err(PROTO));
    assert_eq!(feed(&mut c, &headers(1, false, true, b"\x82")), Err(PROTO));
    // Promises: even, and above every one the server has used.
    let mut c = client_push();
    let id = c.open(true).unwrap();
    let push = |assoc: u32, p: u32| {
        let mut v = vec![];
        frame::write_push_promise(&mut v, assoc, p, b"\x82", true, None);
        v
    };
    assert_eq!(feed(&mut c, &push(id, 3)), Err(PROTO), "odd");
    let mut c = client_push();
    let id = c.open(true).unwrap();
    feed(&mut c, &push(id, 4)).unwrap();
    assert_eq!(feed(&mut c, &push(id, 2)), Err(PROTO), "backwards");
    assert_eq!(feed(&mut c, &push(id, 4)), Err(PROTO), "repeated");
    // A promise on a stream nobody opened, and from a server.
    let mut c = client_push();
    assert_eq!(feed(&mut c, &push(1, 2)), Err(PROTO));
    let mut s = server();
    assert_eq!(feed(&mut s, &push(1, 2)), Err(PROTO));
    // The identifiers a client uses run 1, 3, 5, ...
    let mut c = client();
    assert_eq!(
        [c.open(false), c.open(false), c.open(false)],
        [Ok(1), Ok(3), Ok(5)]
    );
}

#[test]
fn a_stream_over_the_concurrent_limit_is_refused_after_its_block_is_read() {
    let local = Settings {
        max_concurrent_streams: Some(2),
        ..defaults()
    };
    let mut s = Connection::new(
        Role::Server,
        Config {
            local,
            ..Config::default()
        },
    )
    .unwrap();
    let e = s.initial_settings();
    feed(&mut s, &settings_bytes(&[])).unwrap();
    feed(&mut s, &ack_bytes()).unwrap();
    assert_eq!(e, [(2, 0), (3, 2)]);
    feed(&mut s, &headers(1, false, true, b"\x82")).unwrap();
    feed(&mut s, &headers(3, false, true, b"\x82")).unwrap();
    // The third: the block is still handed over (to keep HPACK in step) with
    // an instruction to drop it and refuse the stream.
    assert_eq!(
        feed(&mut s, &headers(5, false, true, b"\x82")),
        Ok(Event::Block {
            stream: 5,
            end_stream: false,
            promised: None,
            how: Handling::Refuse
        })
    );
    assert_eq!(s.streams(), 2);
    assert_eq!(s.state(5), State::Closed);
    // DATA the peer had already sent for it is dropped, not an error.
    assert_eq!(
        feed(&mut s, &data(5, b"x", false)),
        Ok(Event::Data {
            stream: 5,
            len: 1,
            end_stream: false,
            discard: true
        })
    );
    // When one ends, a new one fits.
    feed(&mut s, &rst(1)).unwrap();
    assert!(matches!(
        feed(&mut s, &headers(7, false, true, b"\x82")),
        Ok(Event::Block {
            how: Handling::Deliver,
            ..
        })
    ));
}

#[test]
fn a_continuation_flood_is_stopped_before_any_hpack_decoding() {
    let cfg = Config {
        max_header_block: 1000,
        max_header_frames: 10,
        ..Config::default()
    };
    let mut s = Connection::new(Role::Server, cfg).unwrap();
    feed(&mut s, &settings_bytes(&[])).unwrap();
    // Bytes: a HEADERS and CONTINUATIONs of 300 until the cap.
    assert_eq!(
        feed(&mut s, &headers(1, false, false, &[0x82; 300])),
        Ok(Event::Continued)
    );
    for _ in 0..2 {
        assert_eq!(
            feed(&mut s, &continuation(1, false, &[0x82; 300])),
            Ok(Event::Continued)
        );
    }
    assert_eq!(s.block().len(), 900);
    assert_eq!(
        feed(&mut s, &continuation(1, false, &[0x82; 101])),
        Err(CALM)
    );
    assert!(s.block().len() <= 1000, "never held past the cap");
    // Exactly the cap is fine, and ends the block.
    let mut s = Connection::new(Role::Server, cfg).unwrap();
    feed(&mut s, &settings_bytes(&[])).unwrap();
    feed(&mut s, &headers(1, false, false, &[0x82; 500])).unwrap();
    assert!(matches!(
        feed(&mut s, &continuation(1, true, &[0x82; 500])),
        Ok(Event::Block { .. })
    ));
    assert_eq!(s.block().len(), 1000);
    // A HEADERS that is itself over the cap.
    let mut s = Connection::new(Role::Server, cfg).unwrap();
    feed(&mut s, &settings_bytes(&[])).unwrap();
    assert_eq!(
        feed(&mut s, &headers(1, false, true, &[0x82; 1001])),
        Err(CALM)
    );
    // Frames: empty CONTINUATIONs cost nothing in bytes but are counted.
    let mut s = Connection::new(Role::Server, cfg).unwrap();
    feed(&mut s, &settings_bytes(&[])).unwrap();
    feed(&mut s, &headers(1, false, false, &[])).unwrap();
    for i in 0..8 {
        assert_eq!(
            feed(&mut s, &continuation(1, false, &[])),
            Ok(Event::Continued),
            "{i}"
        );
    }
    // The tenth frame of the block (HEADERS and nine) is the last allowed.
    assert_eq!(
        feed(&mut s, &continuation(1, false, &[])),
        Ok(Event::Continued)
    );
    assert_eq!(feed(&mut s, &continuation(1, false, &[])), Err(CALM));
}

#[test]
fn a_field_block_must_be_contiguous() {
    let open = || {
        let mut s = server();
        feed(&mut s, &headers(1, false, false, b"\x82")).unwrap();
        s
    };
    // Any other frame, on any stream, ends it badly; so does an unknown type.
    for bytes in [
        data(1, b"x", false),
        headers(3, false, true, b"\x82"),
        window_update(0, 1),
        window_update(1, 1),
        rst(1),
        raw(6, 0, 0, &[0; 8]),
        settings_bytes(&[]),
        raw(0x77, 0, 1, b""),
        continuation(3, true, b""),
    ] {
        assert_eq!(feed(&mut open(), &bytes), Err(PROTO), "{bytes:02x?}");
    }
    // A CONTINUATION with no block open.
    assert_eq!(
        feed(&mut server(), &continuation(1, true, b"x")),
        Err(PROTO)
    );
    let mut s = server();
    feed(&mut s, &headers(1, false, true, b"\x82")).unwrap();
    assert_eq!(feed(&mut s, &continuation(1, true, b"x")), Err(PROTO));
    // A PUSH_PROMISE's block likewise.
    let mut c = client_push();
    let id = c.open(true).unwrap();
    let mut v = vec![];
    frame::write_push_promise(&mut v, id, 2, b"\x82", false, None);
    assert_eq!(feed(&mut c, &v), Ok(Event::Continued));
    assert_eq!(feed(&mut c, &data(id, b"x", false)), Err(PROTO));
    let mut c = client_push();
    let id = c.open(true).unwrap();
    feed(&mut c, &v_push(id)).unwrap();
    let mut v = vec![];
    frame::write_push_promise(&mut v, id, 4, b"\x82", false, None);
    feed(&mut c, &v).unwrap();
    assert_eq!(
        feed(&mut c, &continuation(id, true, b"x")),
        Ok(Event::Block {
            stream: id,
            end_stream: false,
            promised: Some(4),
            how: Handling::Deliver
        })
    );
    assert_eq!(c.block(), b"\x82x");
}

#[test]
fn unknown_types_are_ignored_between_blocks() {
    let mut s = server();
    assert_eq!(
        feed(&mut s, &raw(0x77, 0xFF, 1, b"payload")),
        Ok(Event::Ignored)
    );
    assert_eq!(feed(&mut s, &raw(0xFF, 0, 0, b"")), Ok(Event::Ignored));
    assert_eq!(
        feed(&mut s, &raw(0x0A, 0, 99, &[0; 100])),
        Ok(Event::Ignored)
    );
}

#[test]
fn our_own_sends_are_refused_in_the_wrong_state() {
    let (mut s, mut c) = pair(defaults(), defaults());
    use kaih2::SendError::*;
    assert_eq!(c.send_data(1, 1, false), Err(NoStream)); // idle
    assert_eq!(c.send_headers(1, false), Err(NoStream));
    assert_eq!(c.send_rst(1), Err(BadState)); // no RST on idle
    let id = c.open(true).unwrap(); // half-closed (local)
    assert_eq!(c.send_data(id, 1, false), Err(BadState));
    assert_eq!(c.send_headers(id, false), Err(BadState));
    assert_eq!(c.grant(id, 1), Ok(()));
    assert_eq!(c.grant(id, 0), Err(BadState));
    assert_eq!(c.grant(0, 0x7FFF_FFFF), Err(Window));
    assert_eq!(c.grant(99, 1), Err(NoStream));
    c.send_rst(id).unwrap();
    assert_eq!(c.send_rst(id), Err(NoStream), "already closed");
    assert_eq!(c.send_rst(0), Err(BadState));
    assert_eq!(c.send_data(id, 1, false), Err(NoStream));
    assert_eq!(s.send_headers(2, false), Err(NoStream));
    for _ in 0..16 {
        s.send_settings(defaults()).unwrap();
    }
    assert_eq!(s.send_settings(defaults()), Err(TooManySettings));
}
