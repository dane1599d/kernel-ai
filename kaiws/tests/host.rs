//! A connection as the host sees it: masking round trips, fragmented
//! messages across many reads, control frames between fragments, and the
//! close handshake.

mod common;
use common::*;
use kaiws::{Config, Kind, Role, SendError, Session, frame};

/// A deterministic xorshift.
fn rng(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

fn key(seed: &mut u64) -> [u8; 4] {
    (rng(seed) as u32).to_le_bytes()
}

#[test]
fn masking_round_trips_at_every_size_and_read_size() {
    let mut seed = 0x9E37_79B9_7F4A_7C15;
    for n in [
        0, 1, 2, 3, 4, 5, 124, 125, 126, 127, 1000, 65_535, 65_536, 70_000,
    ] {
        let data: Vec<u8> = (0..n).map(|_| rng(&mut seed) as u8).collect();
        let mut c = client();
        let mut wire = vec![];
        c.binary(&mut wire, &data, key(&mut seed)).unwrap();
        if n > 0 {
            assert_ne!(
                &wire[wire.len() - n..],
                &data[..],
                "the payload went masked"
            );
        }
        for chunk in [1, 3, 7, 1000, wire.len()] {
            let mut s = server();
            let (evs, f) = run(&mut s, &wire, chunk);
            assert_eq!(
                (evs, f),
                (vec![Ev::Message(Kind::Binary, data.clone())], None),
                "{n}/{chunk}"
            );
        }
        // And back, unmasked.
        let mut sv = server();
        let mut wire = vec![];
        sv.binary(&mut wire, &data, key(&mut seed)).unwrap();
        assert_eq!(&wire[wire.len() - n..], &data[..]);
        let mut c = client();
        let (evs, f) = run(&mut c, &wire, 5);
        assert_eq!((evs, f), (vec![Ev::Message(Kind::Binary, data)], None));
    }
}

#[test]
fn a_fragmented_text_message_split_across_many_reads() {
    let text = "héllo wörld, € and 🦀 crabs — 日本語";
    let bytes = text.as_bytes();
    // One octet to a fragment: characters are split between frames.
    let mut sv = server();
    let mut wire = vec![];
    for (i, b) in bytes.iter().enumerate() {
        sv.fragment(&mut wire, Kind::Text, i + 1 == bytes.len(), &[*b], K)
            .unwrap();
    }
    for chunk in [1, 2, 3, 4, 5, 9, wire.len()] {
        let mut c = client();
        let (evs, f) = run(&mut c, &wire, chunk);
        assert_eq!(f, None, "chunk {chunk}");
        assert_eq!(
            evs,
            vec![Ev::Message(Kind::Text, bytes.to_vec())],
            "chunk {chunk}"
        );
    }
    // Uneven fragments, masked, to a server.
    let mut seed = 7;
    let mut c = client();
    let mut wire = vec![];
    let mut at = 0;
    while at < bytes.len() {
        let n = (1 + rng(&mut seed) as usize % 7).min(bytes.len() - at);
        let fin = at + n == bytes.len();
        c.fragment(
            &mut wire,
            Kind::Text,
            fin,
            &bytes[at..at + n],
            key(&mut seed),
        )
        .unwrap();
        at += n;
    }
    for chunk in [1, 2, 3, 11, wire.len()] {
        let mut s = server();
        let (evs, f) = run(&mut s, &wire, chunk);
        assert_eq!(
            (evs, f),
            (vec![Ev::Message(Kind::Text, bytes.to_vec())], None)
        );
    }
}

#[test]
fn control_frames_between_fragments_leave_the_message_whole() {
    let mut sv = server();
    let mut wire = vec![];
    sv.fragment(&mut wire, Kind::Binary, false, b"one ", K)
        .unwrap();
    sv.ping(&mut wire, b"p1", K).unwrap();
    sv.fragment(&mut wire, Kind::Binary, false, b"two ", K)
        .unwrap();
    sv.pong(&mut wire, b"", K).unwrap();
    sv.ping(&mut wire, &[7; 125], K).unwrap();
    sv.fragment(&mut wire, Kind::Binary, true, b"three", K)
        .unwrap();
    sv.text(&mut wire, "next", K).unwrap();
    for chunk in [1, 2, 6, wire.len()] {
        let mut c = client();
        let (evs, f) = run(&mut c, &wire, chunk);
        assert_eq!(f, None);
        assert_eq!(
            evs,
            vec![
                Ev::Ping(b"p1".to_vec()),
                Ev::Pong(vec![]),
                Ev::Ping(vec![7; 125]),
                Ev::Message(Kind::Binary, b"one two three".to_vec()),
                Ev::Message(Kind::Text, b"next".to_vec()),
            ],
            "chunk {chunk}"
        );
    }
}

#[test]
fn a_ping_is_answered_with_its_payload() {
    let mut c = client();
    let mut s = server();
    let mut wire = vec![];
    c.ping(&mut wire, b"are you there", K).unwrap();
    let (n, ev) = s.recv(&wire).unwrap();
    assert_eq!(n, wire.len());
    let kaiws::Event::Ping(p) = ev.unwrap() else {
        panic!()
    };
    let p = p.to_vec();
    let mut back = vec![];
    s.pong(&mut back, &p, K).unwrap();
    let (evs, _) = run(&mut c, &back, 4);
    assert_eq!(evs, vec![Ev::Pong(b"are you there".to_vec())]);
}

#[test]
fn the_close_handshake() {
    let mut c = client();
    let mut s = server();
    let mut wire = vec![];
    c.close(&mut wire, Some(1000), "bye", K).unwrap();
    assert_eq!(wire[0], 0x88);
    assert!(!c.is_closed());
    // Nothing may follow our close.
    assert_eq!(c.text(&mut vec![], "x", K), Err(SendError::Closing));
    assert_eq!(c.ping(&mut vec![], b"", K), Err(SendError::Closing));
    assert_eq!(c.close(&mut vec![], None, "", K), Err(SendError::Closing));
    let (evs, f) = run(&mut s, &wire, 3);
    assert_eq!((evs, f), (vec![Ev::Close(Some(1000), "bye".into())], None));
    assert!(s.close_received() && !s.is_closed());
    // The server answers with the code it got.
    let mut back = vec![];
    s.close(&mut back, Some(1000), "", K).unwrap();
    assert!(s.is_closed());
    let (evs, f) = run(&mut c, &back, 1);
    assert_eq!((evs, f), (vec![Ev::Close(Some(1000), String::new())], None));
    assert!(c.is_closed());
    // Anything after the peer's close is an error.
    let f = c.recv(&[0x81, 0x00]).unwrap_err();
    assert_eq!((f.code, f.why), (1002, kaiws::Why::DataAfterClose));
}

#[test]
fn a_close_with_no_code_and_one_with_an_application_code() {
    let mut s = server();
    let mut c = client();
    let mut w = vec![];
    c.close(&mut w, None, "", K).unwrap();
    assert_eq!(w, hex("88 80 37 fa 21 3d"));
    assert_eq!(run(&mut s, &w, 2).0, vec![Ev::Close(None, String::new())]);
    let mut s = server();
    let mut c = client();
    let mut w = vec![];
    c.close(&mut w, Some(4000), "custom ü", K).unwrap();
    assert_eq!(
        run(&mut s, &w, 100).0,
        vec![Ev::Close(Some(4000), "custom ü".into())]
    );
}

#[test]
fn a_failure_is_answered_with_its_code() {
    let mut c = client();
    let f = run(&mut c, &hex("83 00"), 8).1.unwrap();
    assert_eq!(f.code, 1002);
    let mut w = vec![];
    c.close(&mut w, Some(f.code), "protocol error", K).unwrap();
    let mut s = server();
    assert_eq!(
        run(&mut s, &w, 8).0,
        vec![Ev::Close(Some(1002), "protocol error".into())]
    );
}

#[test]
fn what_cannot_be_sent() {
    let mut c = client();
    let mut v = vec![];
    assert_eq!(c.ping(&mut v, &[0; 126], K), Err(SendError::ControlTooLong));
    assert_eq!(c.pong(&mut v, &[0; 126], K), Err(SendError::ControlTooLong));
    assert_eq!(
        c.close(&mut v, Some(1000), &"r".repeat(124), K),
        Err(SendError::ControlTooLong)
    );
    assert_eq!(c.close(&mut v, Some(1000), &"r".repeat(123), K), Ok(()));
    let mut c = client();
    for bad in [0, 999, 1004, 1005, 1006, 1015, 2999, 5000] {
        assert_eq!(
            c.close(&mut v, Some(bad), "", K),
            Err(SendError::BadCloseCode),
            "{bad}"
        );
    }
    assert_eq!(
        c.close(&mut v, None, "reason without a code", K),
        Err(SendError::BadCloseCode)
    );
    assert!(v.len() < 140, "nothing was written for the refused ones");
    // A message start inside an open one, and a continuation of another kind.
    let mut c = client();
    let mut v = vec![];
    c.fragment(&mut v, Kind::Text, false, b"a", K).unwrap();
    assert_eq!(c.text(&mut v, "b", K), Err(SendError::MessageOpen));
    assert_eq!(
        c.fragment(&mut v, Kind::Binary, true, b"b", K),
        Err(SendError::MessageOpen)
    );
    c.fragment(&mut v, Kind::Text, true, b"c", K).unwrap();
    c.text(&mut v, "d", K).unwrap();
}

#[test]
fn an_agreed_reserved_bit_is_let_through_and_the_others_are_not() {
    let cfg = Config {
        rsv_allowed: 0b100,
        ..Config::default()
    };
    let mut c = Session::new(Role::Client, cfg);
    let (evs, f) = run(&mut c, &hex("c1 02 68 69"), 1);
    assert_eq!(
        (evs, f),
        (vec![Ev::Message(Kind::Text, b"hi".to_vec())], None)
    );
    let mut c = Session::new(Role::Client, cfg);
    for b0 in [0xa1, 0x91] {
        let mut c = Session::new(Role::Client, cfg);
        assert_eq!(run(&mut c, &[b0, 0], 8).1.unwrap().why, kaiws::Why::Rsv);
    }
    let _ = &mut c;
}

#[test]
fn the_cap_is_exact_and_buffers_are_reused() {
    let mut sv = server();
    let mut w = vec![];
    sv.binary(&mut w, &[1; 100], K).unwrap();
    sv.binary(&mut w, &[], K).unwrap();
    sv.binary(&mut w, &[2; 100], K).unwrap();
    let mut c = with_cap(Role::Client, 100);
    let (evs, f) = run(&mut c, &w, 7);
    assert_eq!(f, None);
    assert_eq!(evs.len(), 3);
    assert!(c.capacity() <= 100);
    let mut sv = server();
    let mut w = vec![];
    sv.binary(&mut w, &[1; 101], K).unwrap();
    let mut c = with_cap(Role::Client, 100);
    assert_eq!(run(&mut c, &w, 7).1.unwrap().code, 1009);
}

#[test]
fn any_read_size_gives_the_same_events() {
    let mut seed = 42;
    for round in 0..40 {
        let mut c = client();
        let mut wire = vec![];
        let mut open = false;
        for _ in 0..30 {
            let n = rng(&mut seed) as usize % 300;
            let d: Vec<u8> = (0..n).map(|_| rng(&mut seed) as u8).collect();
            match rng(&mut seed) % 6 {
                0 => c.ping(&mut wire, &d[..n.min(125)], key(&mut seed)).unwrap(),
                1 => c.pong(&mut wire, &d[..n.min(125)], key(&mut seed)).unwrap(),
                2 | 3 => {
                    let fin = rng(&mut seed).is_multiple_of(2);
                    c.fragment(&mut wire, Kind::Binary, fin, &d, key(&mut seed))
                        .unwrap();
                    open = !fin;
                }
                _ => {
                    if !open {
                        c.binary(&mut wire, &d, key(&mut seed)).unwrap();
                    }
                }
            }
        }
        let whole = run(&mut server(), &wire, wire.len());
        for chunk in [1, 2, 3, 5, 13, 64, 257] {
            assert_eq!(
                run(&mut server(), &wire, chunk),
                whole,
                "round {round} chunk {chunk}"
            );
        }
        assert_eq!(whole.1, None);
    }
    let _ = frame::TEXT;
}
