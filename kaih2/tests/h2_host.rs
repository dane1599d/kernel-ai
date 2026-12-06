//! Frames byte for byte, round trips of all ten types, SETTINGS, flow control,
//! the stream state machine, and HPACK blocks carried end to end.

mod common;
mod h2common;
use common::hex;
use h2common::*;
use kaih2::frame::{self, Frame, Priority};
use kaih2::{
    Code, Connection, Decoder, Encoder, Event, Failure, Handling, Huffman, Indexing, Limits, Role,
    SendError, Settings, State,
};

fn one(bytes: &[u8]) -> Frame<'_> {
    let (f, n) = frame::decode(bytes, (1 << 24) - 1).unwrap().unwrap();
    assert_eq!(n, bytes.len());
    f
}

#[test]
fn the_preface_is_checked_a_byte_at_a_time() {
    let p = frame::PREFACE;
    assert_eq!(p, b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n");
    assert_eq!(frame::check_preface(p), Ok(Some(24)));
    assert_eq!(
        frame::check_preface(&[p.as_slice(), b"more"].concat()),
        Ok(Some(24))
    );
    for n in 0..24 {
        assert_eq!(frame::check_preface(&p[..n]), Ok(None), "{n}");
        let mut bad = p[..=n].to_vec();
        bad[n] ^= 0x20;
        assert_eq!(
            frame::check_preface(&bad),
            Err(Failure::Connection(Code::ProtocolError)),
            "{n}"
        );
    }
}

#[test]
fn frames_are_exact_bytes() {
    let mut v = vec![];
    frame::write_settings_ack(&mut v);
    assert_eq!(v, hex("000000 04 01 00000000"));
    let mut v = vec![];
    frame::write_ping(&mut v, *b"12345678", false);
    assert_eq!(v, hex("000008 06 00 00000000 3132333435363738"));
    let mut v = vec![];
    frame::write_ping(&mut v, *b"12345678", true);
    assert_eq!(v[4], 1);
    let mut v = vec![];
    frame::write_window_update(&mut v, 3, 0x7FFF_FFFF);
    assert_eq!(v, hex("000004 08 00 00000003 7fffffff"));
    let mut v = vec![];
    frame::write_rst_stream(&mut v, 5, Code::Cancel);
    assert_eq!(v, hex("000004 03 00 00000005 00000008"));
    let mut v = vec![];
    frame::write_settings(&mut v, &[(3, 100), (4, 65536)]);
    assert_eq!(v, hex("00000c 04 00 00000000 0003 00000064 0004 00010000"));
    let mut v = vec![];
    frame::write_goaway(&mut v, 7, Code::EnhanceYourCalm, b"slow");
    assert_eq!(v, hex("00000c 07 00 00000000 00000007 0000000b 736c6f77"));
    let mut v = vec![];
    frame::write_data(&mut v, 1, b"hi", true, Some(2));
    assert_eq!(v, hex("000005 00 09 00000001 02 6869 0000"));
    let mut v = vec![];
    frame::write_headers(&mut v, 1, b"\x82", false, true, None, None);
    assert_eq!(v, hex("000001 01 04 00000001 82"));
    let mut v = vec![];
    let pr = Priority {
        dependency: 3,
        exclusive: true,
        weight: 15,
    };
    frame::write_priority(&mut v, 5, pr);
    assert_eq!(v, hex("000005 02 00 00000005 80000003 0f"));
    let mut v = vec![];
    frame::write_push_promise(&mut v, 1, 2, b"\x82", true, None);
    assert_eq!(v, hex("000005 05 04 00000001 00000002 82"));
    assert_eq!(raw(9, 4, 1, b"x"), hex("000001 09 04 00000001 78"));
}

#[test]
fn all_ten_types_round_trip() {
    let mut v = vec![];
    frame::write_data(&mut v, 1, b"body", true, Some(3));
    assert_eq!(
        one(&v),
        Frame::Data {
            stream: 1,
            end_stream: true,
            data: b"body",
            flow_len: 1 + 4 + 3
        }
    );
    let pr = Priority {
        dependency: 9,
        exclusive: false,
        weight: 200,
    };
    let mut v = vec![];
    frame::write_headers(&mut v, 3, b"abc", true, false, Some(pr), Some(4));
    assert_eq!(
        one(&v),
        Frame::Headers {
            stream: 3,
            end_stream: true,
            end_headers: false,
            priority: Some(pr),
            fragment: b"abc"
        }
    );
    let mut v = vec![];
    frame::write_priority(&mut v, 3, pr);
    assert_eq!(
        one(&v),
        Frame::Priority {
            stream: 3,
            priority: pr
        }
    );
    let mut v = vec![];
    frame::write_rst_stream(&mut v, 3, Code::Other(77));
    assert_eq!(
        one(&v),
        Frame::RstStream {
            stream: 3,
            code: Code::Other(77)
        }
    );
    let mut v = vec![];
    frame::write_settings(&mut v, &[(1, 0), (2, 1), (4, 5)]);
    let Frame::Settings { ack, entries } = one(&v) else {
        panic!()
    };
    assert!(!ack);
    assert_eq!(entries.iter().collect::<Vec<_>>(), [(1, 0), (2, 1), (4, 5)]);
    let mut v = vec![];
    frame::write_push_promise(&mut v, 1, 4, b"zz", false, Some(1));
    assert_eq!(
        one(&v),
        Frame::PushPromise {
            stream: 1,
            promised: 4,
            end_headers: false,
            fragment: b"zz"
        }
    );
    let mut v = vec![];
    frame::write_ping(&mut v, [1, 2, 3, 4, 5, 6, 7, 8], true);
    assert_eq!(
        one(&v),
        Frame::Ping {
            ack: true,
            data: [1, 2, 3, 4, 5, 6, 7, 8]
        }
    );
    let mut v = vec![];
    frame::write_goaway(&mut v, 11, Code::NoError, b"bye");
    assert_eq!(
        one(&v),
        Frame::GoAway {
            last_stream: 11,
            code: Code::NoError,
            debug: b"bye"
        }
    );
    let mut v = vec![];
    frame::write_window_update(&mut v, 0, 1000);
    assert_eq!(
        one(&v),
        Frame::WindowUpdate {
            stream: 0,
            increment: 1000
        }
    );
    let v = continuation(3, true, b"tail");
    assert_eq!(
        one(&v),
        Frame::Continuation {
            stream: 3,
            end_headers: true,
            fragment: b"tail"
        }
    );
    // A type this crate does not know, and flags it does not know.
    let v = raw(0xEE, 0xFF, 7, b"payload");
    assert_eq!(
        one(&v),
        Frame::Unknown {
            ty: 0xEE,
            stream: 7,
            len: 7
        }
    );
    let v = raw(frame::PING, 0xFE, 0, &[0; 8]);
    assert_eq!(
        one(&v),
        Frame::Ping {
            ack: false,
            data: [0; 8]
        }
    );
}

#[test]
fn a_partial_buffer_asks_for_more_and_a_long_one_leaves_the_rest() {
    let mut v = vec![];
    frame::write_data(&mut v, 1, b"0123456789", false, None);
    for n in 0..v.len() {
        assert_eq!(frame::decode(&v[..n], 16384), Ok(None), "{n}");
    }
    let mut two = v.clone();
    two.extend_from_slice(&ack_bytes());
    let (f, n) = frame::decode(&two, 16384).unwrap().unwrap();
    assert_eq!(n, v.len());
    assert!(matches!(f, Frame::Data { .. }));
    let (f, m) = frame::decode(&two[n..], 16384).unwrap().unwrap();
    assert_eq!(n + m, two.len());
    assert!(matches!(f, Frame::Settings { ack: true, .. }));
    // The reserved bit of a stream id is ignored, and of a window increment.
    let v = raw(
        frame::WINDOW_UPDATE,
        0,
        0x8000_0003,
        &0x8000_0005u32.to_be_bytes(),
    );
    assert_eq!(
        one(&v),
        Frame::WindowUpdate {
            stream: 3,
            increment: 5
        }
    );
}

#[test]
fn a_header_block_is_split_over_continuations() {
    let block: Vec<u8> = (0..100u8).collect();
    let mut out = vec![];
    frame::write_header_block(&mut out, 1, &block, true, 40);
    // 40 + 40 + 20: HEADERS then two CONTINUATIONs, END_HEADERS on the last.
    let mut pos = 0;
    let mut got = vec![];
    let mut ends = vec![];
    while pos < out.len() {
        let (f, n) = frame::decode(&out[pos..], 40).unwrap().unwrap();
        pos += n;
        match f {
            Frame::Headers {
                fragment,
                end_stream,
                end_headers,
                ..
            } => {
                assert!(end_stream);
                got.extend_from_slice(fragment);
                ends.push(end_headers);
            }
            Frame::Continuation {
                fragment,
                end_headers,
                ..
            } => {
                got.extend_from_slice(fragment);
                ends.push(end_headers);
            }
            _ => panic!(),
        }
    }
    assert_eq!(got, block);
    assert_eq!(ends, [false, false, true]);
    // An empty block is one HEADERS; an exact multiple has no empty tail.
    let mut out = vec![];
    frame::write_header_block(&mut out, 1, &[], false, 40);
    assert_eq!(out, hex("000000 01 04 00000001"));
    let mut out = vec![];
    frame::write_header_block(&mut out, 1, &block[..80], false, 40);
    assert_eq!(out.len(), 9 + 40 + 9 + 40);
}

#[test]
fn settings_ranges_and_entries() {
    let mut s = Settings::default();
    assert_eq!(s.entries(), vec![]);
    s.apply(1, 0).unwrap();
    s.apply(2, 0).unwrap();
    s.apply(3, 0).unwrap();
    s.apply(4, 0x7FFF_FFFF).unwrap();
    s.apply(5, 16_777_215).unwrap();
    s.apply(6, 9).unwrap();
    s.apply(0x99, 1234).unwrap(); // unknown: ignored
    assert_eq!(
        s,
        Settings {
            header_table_size: 0,
            enable_push: false,
            max_concurrent_streams: Some(0),
            initial_window_size: 0x7FFF_FFFF,
            max_frame_size: 16_777_215,
            max_header_list_size: Some(9),
        }
    );
    assert_eq!(
        s.entries(),
        [
            (1, 0),
            (2, 0),
            (3, 0),
            (4, 0x7FFF_FFFF),
            (5, 16_777_215),
            (6, 9)
        ]
    );
    // Later entries win, in order.
    let mut s = Settings::default();
    s.apply(4, 10).unwrap();
    s.apply(4, 20).unwrap();
    assert_eq!(s.initial_window_size, 20);
}

#[test]
fn a_handshake_applies_settings_when_they_are_acknowledged() {
    let local = Settings {
        initial_window_size: 1000,
        max_frame_size: 32_768,
        header_table_size: 512,
        ..defaults()
    };
    let mut s = Connection::new(
        Role::Server,
        kaih2::Config {
            local,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(s.max_recv_frame(), 16_384, "not yet acknowledged");
    let entries = s.initial_settings();
    assert!(entries.contains(&(4, 1000)));
    assert_eq!(
        feed(&mut s, &settings_bytes(&[(5, 20_000), (4, 70_000)])),
        Ok(Event::Settings)
    );
    assert_eq!(s.peer().max_frame_size, 20_000);
    assert_eq!(s.peer().initial_window_size, 70_000);
    let Ok(Event::SettingsAck(a)) = feed(&mut s, &ack_bytes()) else {
        panic!()
    };
    assert_eq!(a, local);
    assert_eq!(s.max_recv_frame(), 32_768);
    assert_eq!(s.local().header_table_size, 512);
}

#[test]
fn a_request_and_response_walk_the_states() {
    let (mut s, mut c) = pair(defaults(), defaults());
    let id = c.open(false).unwrap();
    assert_eq!(id, 1);
    assert_eq!(c.state(1), State::Open);
    assert_eq!(c.state(3), State::Idle);
    assert_eq!(
        feed(&mut s, &headers(1, false, true, b"\x82")),
        Ok(Event::Block {
            stream: 1,
            end_stream: false,
            promised: None,
            how: Handling::Deliver
        })
    );
    assert_eq!(s.block(), b"\x82");
    assert_eq!(s.state(1), State::Open);
    // The client sends a body and ends.
    c.send_data(1, 5, true).unwrap();
    assert_eq!(c.state(1), State::HalfClosedLocal);
    assert_eq!(
        feed(&mut s, &data(1, b"hello", true)),
        Ok(Event::Data {
            stream: 1,
            len: 5,
            end_stream: true,
            discard: false
        })
    );
    assert_eq!(s.state(1), State::HalfClosedRemote);
    // The server answers and ends: closed on both sides.
    s.send_headers(1, false).unwrap();
    s.send_data(1, 3, true).unwrap();
    assert_eq!(s.state(1), State::Closed);
    assert_eq!(s.streams(), 0);
    feed(&mut c, &headers(1, false, true, b"\x88")).unwrap();
    assert_eq!(
        feed(&mut c, &data(1, b"abc", true)),
        Ok(Event::Data {
            stream: 1,
            len: 3,
            end_stream: true,
            discard: false
        })
    );
    assert_eq!(c.state(1), State::Closed);
    assert_eq!(c.streams(), 0);
    // The next stream is 3.
    assert_eq!(c.open(true).unwrap(), 3);
    assert_eq!(c.state(3), State::HalfClosedLocal);
}

#[test]
fn flow_control_windows_move_with_data_and_updates() {
    let (mut s, mut c) = pair(defaults(), defaults());
    let id = c.open(false).unwrap();
    feed(&mut s, &headers(id, false, true, b"\x82")).unwrap();
    assert_eq!(c.send_window(id), Some(65_535));
    for n in [16_384, 16_384, 16_384, 10_848] {
        c.send_data(id, n, false).unwrap();
    }
    assert_eq!(
        (c.send_window(id), c.send_window(0)),
        (Some(5_535), Some(5_535))
    );
    assert_eq!(c.send_data(id, 5_536, false), Err(SendError::Window));
    // The server receives, and the application hands the octets back.
    let d = vec![0u8; 16_384];
    for _ in 0..3 {
        feed(&mut s, &data(id, &d, false)).unwrap();
    }
    feed(&mut s, &data(id, &vec![0; 10_848], false)).unwrap();
    assert_eq!(s.recv_window(id), Some(5_535));
    s.grant(id, 60_000).unwrap();
    s.grant(0, 60_000).unwrap();
    assert_eq!(s.recv_window(id), Some(65_535));
    // The client's send window grows with the WINDOW_UPDATEs.
    assert_eq!(
        feed(&mut c, &window_update(id, 60_000)),
        Ok(Event::WindowUpdate {
            stream: id,
            increment: 60_000
        })
    );
    feed(&mut c, &window_update(0, 60_000)).unwrap();
    assert_eq!(c.send_window(id), Some(65_535));
    assert_eq!(c.send_window(0), Some(65_535));
    // A frame larger than the peer's frame size is not sent.
    assert_eq!(
        c.send_data(id, 16_385, false),
        Err(SendError::FrameTooLarge)
    );
}

#[test]
fn a_new_initial_window_size_moves_every_stream_window_by_the_difference() {
    let (mut s, _) = pair(defaults(), defaults());
    for id in [1, 3, 5] {
        feed(&mut s, &headers(id, false, true, b"\x82")).unwrap();
    }
    s.send_data(1, 1000, false).unwrap();
    // The peer raises 65,535 to 100,000: +34,465 on each.
    feed(&mut s, &settings_bytes(&[(4, 100_000)])).unwrap();
    assert_eq!(s.send_window(1), Some(100_000 - 1000));
    assert_eq!(s.send_window(3), Some(100_000));
    assert_eq!(
        s.send_window(0),
        Some(65_535 - 1000),
        "the connection's does not move"
    );
    // Down to 500: the window of stream 1 goes negative and cannot send.
    feed(&mut s, &settings_bytes(&[(4, 500)])).unwrap();
    assert_eq!(s.send_window(1), Some(0));
    assert_eq!(s.send_window(3), Some(500));
    assert_eq!(s.send_data(1, 1, false), Err(SendError::Window));
    feed(&mut s, &window_update(1, 600)).unwrap();
    assert_eq!(s.send_window(1), Some(100));
    // New streams start at the new size.
    feed(&mut s, &headers(7, false, true, b"\x82")).unwrap();
    assert_eq!(s.send_window(7), Some(500));
}

#[test]
fn a_ping_and_a_goaway_are_events() {
    let mut s = server();
    let mut v = vec![];
    frame::write_ping(&mut v, [9; 8], false);
    assert_eq!(feed(&mut s, &v), Ok(Event::Ping { data: [9; 8] }));
    let mut v = vec![];
    frame::write_ping(&mut v, [9; 8], true);
    assert_eq!(feed(&mut s, &v), Ok(Event::PingAck { data: [9; 8] }));
    let mut c = client();
    let mut v = vec![];
    frame::write_goaway(&mut v, 3, Code::NoError, b"");
    assert_eq!(
        feed(&mut c, &v),
        Ok(Event::GoAway {
            last_stream: 3,
            code: Code::NoError
        })
    );
    assert_eq!(c.goaway_received(), Some((3, Code::NoError)));
    assert_eq!(c.open(false), Err(SendError::GoAway));
}

#[test]
fn a_push_reserves_a_stream_and_its_response_opens_it() {
    let (mut s, mut c) = pair(defaults(), push_on());
    let _ = &mut s;
    let id = c.open(true).unwrap();
    let mut v = vec![];
    frame::write_push_promise(&mut v, id, 2, b"\x82", true, None);
    assert_eq!(
        feed(&mut c, &v),
        Ok(Event::Block {
            stream: id,
            end_stream: false,
            promised: Some(2),
            how: Handling::Deliver
        })
    );
    assert_eq!(c.state(2), State::ReservedRemote);
    assert_eq!(c.state(4), State::Idle);
    feed(&mut c, &headers(2, false, true, b"\x88")).unwrap();
    assert_eq!(c.state(2), State::HalfClosedLocal);
    feed(&mut c, &data(2, b"pushed", true)).unwrap();
    assert_eq!(c.state(2), State::Closed);
    // A client that has said no push, and had it acknowledged, takes none.
    let off = Settings {
        enable_push: false,
        ..defaults()
    };
    let (_, mut c) = pair(defaults(), off);
    let id = c.open(true).unwrap();
    let mut v = vec![];
    frame::write_push_promise(&mut v, id, 2, b"\x82", true, None);
    assert_eq!(
        feed(&mut c, &v),
        Err(Failure::Connection(Code::ProtocolError))
    );
}

#[test]
fn rst_stream_closes_and_frames_in_flight_are_dropped_quietly() {
    let (mut s, mut c) = pair(defaults(), defaults());
    let id = c.open(false).unwrap();
    feed(&mut s, &headers(id, false, true, b"\x82")).unwrap();
    // We reset a stream the peer may have written to already.
    s.send_rst(id).unwrap();
    assert_eq!(s.state(id), State::Closed);
    assert_eq!(
        feed(&mut s, &data(id, b"late", false)),
        Ok(Event::Data {
            stream: id,
            len: 4,
            end_stream: false,
            discard: true
        })
    );
    assert_eq!(s.recv_window(0), Some(65_535 - 4), "it still counted");
    assert_eq!(
        feed(&mut s, &headers(id, false, true, b"\x82")),
        Ok(Event::Block {
            stream: id,
            end_stream: false,
            promised: None,
            how: Handling::Discard
        })
    );
    assert_eq!(feed(&mut s, &window_update(id, 5)), Ok(Event::Ignored));
    assert_eq!(feed(&mut s, &rst(id)), Ok(Event::Ignored));
    // The peer's own reset is an event.
    let id = c.open(false).unwrap();
    feed(&mut s, &headers(id, false, true, b"\x82")).unwrap();
    assert_eq!(
        feed(&mut s, &rst(id)),
        Ok(Event::Reset {
            stream: id,
            code: Code::Cancel
        })
    );
    assert_eq!(s.state(id), State::Closed);
}

#[test]
fn hpack_blocks_travel_through_the_frames_and_back() {
    let (mut s, mut c) = pair(defaults(), defaults());
    let mut enc = Encoder::new(Huffman::Smaller);
    let mut dec = Decoder::new(Limits::default());
    let list: Vec<(String, String)> = (0..60)
        .map(|i| (format!("x-header-{i}"), "v".repeat(30 + i)))
        .collect();
    let owned: Vec<(&[u8], &[u8], Indexing)> = list
        .iter()
        .map(|(n, v)| (n.as_bytes(), v.as_bytes(), Indexing::Add))
        .collect();
    let mut block = vec![];
    enc.encode(owned, &mut block);
    assert!(block.len() > 1000);
    let id = c.open(true).unwrap();
    let mut wire = vec![];
    frame::write_header_block(&mut wire, id, &block, true, 400);
    let mut pos = 0;
    let mut result = None;
    while pos < wire.len() {
        let (f, n) = frame::decode(&wire[pos..], s.max_recv_frame())
            .unwrap()
            .unwrap();
        pos += n;
        match s.recv(&f).unwrap() {
            Event::Continued => {}
            Event::Block {
                stream, end_stream, ..
            } => {
                assert_eq!((stream, end_stream), (id, true));
                let mut got = vec![];
                dec.decode(s.block(), |f| got.push((f.name.to_vec(), f.value.to_vec())))
                    .unwrap();
                result = Some(got);
            }
            e => panic!("{e:?}"),
        }
    }
    let want: Vec<_> = list
        .iter()
        .map(|(n, v)| (n.clone().into_bytes(), v.clone().into_bytes()))
        .collect();
    assert_eq!(result.unwrap(), want);
    assert_eq!(s.state(id), State::HalfClosedRemote);
}

#[test]
fn only_a_client_opens_and_the_peer_limit_is_kept() {
    let (mut s, mut c) = pair(
        Settings {
            max_concurrent_streams: Some(2),
            ..defaults()
        },
        defaults(),
    );
    assert_eq!(s.open(false), Err(SendError::NotClient));
    // The server told the client 2; the client's own limit is the server's.
    feed(&mut c, &settings_bytes(&[(3, 2)])).unwrap();
    assert_eq!(c.open(false), Ok(1));
    assert_eq!(c.open(false), Ok(3));
    assert_eq!(c.open(false), Err(SendError::StreamLimit));
    assert_eq!(c.send_rst(1), Ok(()));
    assert_eq!(c.open(false), Ok(5));
    let _ = &mut s;
}
