//! A hostile peer, frame layer: every one of these ends in the close code of
//! RFC 6455 (1002, 1007 or 1009) and a named reason, never a panic, whether
//! the stream arrives whole or an octet at a time.

mod common;
use common::*;
use kaiws::{Role, Why, valid_close_code};

fn expect(role: Role, stream: &[u8], code: u16, why: Why) {
    let f = fails(role, stream);
    assert_eq!((f.code, f.why), (code, why), "{stream:02x?}");
}

#[test]
fn frame_shape() {
    // A masked frame from the server, an unmasked one to the server.
    expect(
        Role::Client,
        &hex("81 85 37 fa 21 3d 7f 9f 4d 51 58"),
        1002,
        Why::Masked,
    );
    expect(Role::Client, &hex("88 80 00 00 00 00"), 1002, Why::Masked);
    expect(
        Role::Server,
        &hex("81 05 48 65 6c 6c 6f"),
        1002,
        Why::Unmasked,
    );
    expect(Role::Server, &hex("81 00"), 1002, Why::Unmasked);
    // Reserved bits with no extension agreed, on data and control frames.
    for b0 in [0xc1, 0xa1, 0x91, 0xf1, 0x41, 0xc8, 0xc9, 0xca] {
        expect(Role::Client, &[b0, 0], 1002, Why::Rsv);
    }
    // Opcodes that do not exist.
    for op in (3..8).chain(0xb..=0xf) {
        expect(Role::Client, &[0x80 | op, 0], 1002, Why::Opcode);
        expect(Role::Client, &[op, 0], 1002, Why::Opcode);
    }
    // Control frames: over 125 octets (from the header alone), or fragmented.
    for op in [0x88, 0x89, 0x8a] {
        expect(Role::Client, &[op, 126, 0, 126], 1002, Why::ControlTooLong);
        expect(
            Role::Client,
            &[op, 127, 0, 0, 0, 0, 0, 1, 0, 0],
            1002,
            Why::ControlTooLong,
        );
        expect(Role::Client, &[op & 0x7f, 0], 1002, Why::ControlFragmented);
    }
    // A 64-bit length with the top bit set, or a length not in its shortest form.
    for b in [0x80, 0xff] {
        expect(
            Role::Client,
            &[0x82, 127, b, 0, 0, 0, 0, 0, 0, 0],
            1002,
            Why::LengthTopBit,
        );
        expect(
            Role::Client,
            &[0x82, 127, b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
            1002,
            Why::LengthTopBit,
        );
    }
    for head in [
        &[0x82u8, 126, 0, 0][..],
        &[0x82, 126, 0, 5],
        &[0x82, 126, 0, 125],
        &[0x82, 127, 0, 0, 0, 0, 0, 0, 0, 0],
        &[0x82, 127, 0, 0, 0, 0, 0, 0, 0, 5],
        &[0x82, 127, 0, 0, 0, 0, 0, 0, 0xff, 0xff],
    ] {
        expect(Role::Client, head, 1002, Why::LengthNotShortest);
    }
}

#[test]
fn the_edges_of_the_length_forms_are_allowed() {
    for (head, n) in [
        (hex("82 7e 00 7e"), 126),
        (hex("82 7e ff ff"), 65_535),
        (hex("82 7f 00 00 00 00 00 01 00 00"), 65_536),
    ] {
        let mut c = with_cap(Role::Client, 1 << 20);
        let mut w = head;
        w.extend(vec![5; n]);
        assert_eq!(
            run(&mut c, &w, 1000).0,
            vec![Ev::Message(kaiws::Kind::Binary, vec![5; n])]
        );
    }
}

#[test]
fn messages_over_the_cap_fail_from_the_header() {
    // Across fragments: the second header passes the cap, before its payload.
    let mut w = hex("02 3c");
    w.extend(vec![0; 60]);
    w.extend(hex("00 3c"));
    let mut c = with_cap(Role::Client, 100);
    let (evs, f) = run(&mut c, &w, 1);
    assert!(evs.is_empty());
    let f = f.unwrap();
    assert_eq!((f.code, f.why), (1009, Why::MessageTooBig));
    assert!(c.capacity() <= 100);
    // A huge declared length with no payload at all: refused, and nothing held.
    for head in [
        hex("82 7f 00 00 01 00 00 00 00 00"),
        hex("82 7f 7f ff ff ff ff ff ff ff"),
        hex("82 7e ff ff"),
    ] {
        let mut c = with_cap(Role::Client, 1000);
        assert_eq!(run(&mut c, &head, 1).1.unwrap().code, 1009);
        assert_eq!(c.capacity(), 0);
    }
    // The same for a server (masked frames).
    let mut s = with_cap(Role::Server, 10);
    let mut w = hex("82 8b 00 00 00 00");
    w.extend(vec![0; 11]);
    assert_eq!(run(&mut s, &w, 3).1.unwrap().code, 1009);
    // The cap is no limit on control frames, nor a zero cap on empty messages.
    let mut c = with_cap(Role::Client, 0);
    assert_eq!(run(&mut c, &hex("89 02 61 62 82 00"), 1).1, None);
}

#[test]
fn fragments_out_of_order() {
    // A continuation with no start, at the start and after a whole message.
    expect(
        Role::Client,
        &hex("80 00"),
        1002,
        Why::ContinuationWithoutStart,
    );
    expect(
        Role::Client,
        &hex("80 01 61"),
        1002,
        Why::ContinuationWithoutStart,
    );
    expect(
        Role::Client,
        &hex("81 01 61 80 01 62"),
        1002,
        Why::ContinuationWithoutStart,
    );
    // A new start before the last message finished.
    expect(
        Role::Client,
        &hex("01 01 41 01 01 42"),
        1002,
        Why::StartDuringMessage,
    );
    expect(
        Role::Client,
        &hex("01 01 41 02 01 42"),
        1002,
        Why::StartDuringMessage,
    );
    expect(
        Role::Client,
        &hex("02 01 41 81 01 42"),
        1002,
        Why::StartDuringMessage,
    );
    // Control frames between fragments are fine.
    let mut c = client();
    let (evs, f) = run(&mut c, &hex("01 01 41 89 00 80 01 42"), 1);
    assert_eq!((evs.len(), f), (2, None));
}

#[test]
fn text_that_is_not_utf8() {
    for bad in [
        "ff",
        "c0 80",
        "c1 bf",
        "80",
        "ed a0 80",
        "f4 90 80 80",
        "f5 80 80 80",
        "e0 80 80",
        "c3 28",
        "e2 82 28",
        "f0 9f 98",
    ] {
        let p = hex(bad);
        let mut w = vec![0x81, p.len() as u8];
        w.extend(&p);
        expect(Role::Client, &w, 1007, Why::BadUtf8);
    }
    // Cut off in the middle of a character at the end of the message.
    expect(Role::Client, &hex("81 01 c3"), 1007, Why::BadUtf8);
    expect(Role::Client, &hex("01 02 e2 82 80 00"), 1007, Why::BadUtf8);
    // Split across fragments, wrongly: the continuation byte is missing.
    expect(
        Role::Client,
        &hex("01 01 e2 00 01 82 80 01 41"),
        1007,
        Why::BadUtf8,
    );
    expect(Role::Client, &hex("01 01 e2 80 01 41"), 1007, Why::BadUtf8);
    // ... and rightly: the euro sign in three frames, a crab in four.
    let mut c = client();
    let ok = hex("01 01 e2 00 01 82 80 01 ac 01 01 f0 00 01 9f 00 01 a6 80 01 80");
    let (evs, f) = run(&mut c, &ok, 1);
    assert_eq!(f, None);
    assert_eq!(
        evs,
        vec![
            Ev::Message(kaiws::Kind::Text, "€".into()),
            Ev::Message(kaiws::Kind::Text, "🦀".into())
        ]
    );
    // Caught as it arrives, not at the end: one bad octet of a large frame.
    let mut c = client();
    let (_, f) = run(&mut c, &hex("81 7e 04 00 41 ff"), 1);
    assert_eq!(f.unwrap().code, 1007);
    // Binary may hold anything.
    let mut c = client();
    assert_eq!(run(&mut c, &hex("82 02 ff c0"), 1).1, None);
}

#[test]
fn close_frames() {
    expect(Role::Client, &hex("88 01 03"), 1002, Why::ClosePayload);
    expect(Role::Client, &hex("88 01 00"), 1002, Why::ClosePayload);
    for code in [
        0u16, 1, 999, 1004, 1005, 1006, 1015, 1016, 1100, 2000, 2999, 5000, 65_535,
    ] {
        let mut w = vec![0x88, 2];
        w.extend(code.to_be_bytes());
        expect(Role::Client, &w, 1002, Why::CloseCode);
    }
    // A reason that is not UTF-8.
    expect(
        Role::Client,
        &hex("88 04 03 e8 ff fe"),
        1007,
        Why::CloseReasonUtf8,
    );
    expect(
        Role::Client,
        &hex("88 04 03 e8 c3 28"),
        1007,
        Why::CloseReasonUtf8,
    );
    expect(
        Role::Client,
        &hex("88 03 03 e8 e2"),
        1007,
        Why::CloseReasonUtf8,
    );
    // The codes that are allowed, and the sender's own check agrees.
    for code in (0..=u16::MAX).filter(|&c| valid_close_code(c)) {
        let mut w = vec![0x88, 2];
        w.extend(code.to_be_bytes());
        let mut c = client();
        assert_eq!(
            run(&mut c, &w, 1).0,
            vec![Ev::Close(Some(code), String::new())],
            "{code}"
        );
    }
    assert!(
        valid_close_code(1000)
            && valid_close_code(1011)
            && valid_close_code(3000)
            && valid_close_code(4999)
    );
    assert!(!valid_close_code(1005) && !valid_close_code(1006) && !valid_close_code(1015));
}

#[test]
fn nothing_after_the_peers_close_and_a_failure_is_final() {
    let mut c = client();
    let mut w = hex("88 00");
    w.extend(hex("81 00"));
    let (evs, f) = run(&mut c, &w, 100);
    assert_eq!(evs, vec![Ev::Close(None, String::new())]);
    assert_eq!(f.unwrap().why, Why::DataAfterClose);
    // After a failure every later read gives the same failure.
    let mut c = client();
    let f = c.recv(&hex("83 00")).unwrap_err();
    for _ in 0..3 {
        assert_eq!(c.recv(&hex("81 00")).unwrap_err(), f);
        assert_eq!(c.recv(&[]).unwrap_err(), f);
    }
}

#[test]
fn random_streams_end_in_ok_or_a_named_code_and_the_read_size_never_matters() {
    let mut seed = 0x2545_F491_4F6C_DD1D_u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut valid = vec![];
    for role in [Role::Client, Role::Server] {
        let mut a = kaiws::Session::new(
            if role == Role::Client {
                Role::Server
            } else {
                Role::Client
            },
            kaiws::Config::default(),
        );
        let mut w = vec![];
        let k = [1, 2, 3, 4];
        a.fragment(&mut w, kaiws::Kind::Text, false, "h€llo".as_bytes(), k)
            .unwrap();
        a.ping(&mut w, b"abc", k).unwrap();
        a.fragment(&mut w, kaiws::Kind::Text, true, " wörld".as_bytes(), k)
            .unwrap();
        a.binary(&mut w, &[9; 300], k).unwrap();
        a.close(&mut w, Some(1000), "done", k).unwrap();
        valid.push((role, w));
    }
    let (mut oks, mut fails_n) = (0, 0);
    for _ in 0..3000 {
        let (role, base) = &valid[next() as usize % 2];
        let mut w = base.clone();
        for _ in 0..1 + next() % 3 {
            match next() % 3 {
                0 => {
                    let i = next() as usize % w.len();
                    w[i] ^= 1 << (next() % 8);
                }
                1 => {
                    let i = next() as usize % w.len();
                    w[i] = next() as u8;
                }
                _ => w.truncate(1 + next() as usize % w.len()),
            }
        }
        let a = run(&mut with_cap(*role, 400), &w, w.len());
        let b = run(&mut with_cap(*role, 400), &w, 1);
        let c = run(&mut with_cap(*role, 400), &w, 7);
        assert_eq!(a, b);
        assert_eq!(a, c);
        match a.1 {
            Some(f) => {
                assert!(matches!(f.code, 1002 | 1007 | 1009));
                fails_n += 1;
            }
            None => oks += 1,
        }
    }
    assert!(
        oks > 100 && fails_n > 100,
        "{oks} ok, {fails_n} failed: the mutations should do both"
    );
}
