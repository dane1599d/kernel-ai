//! permessage-deflate (RFC 7692): the examples of section 7.2.3 byte for byte,
//! context takeover and its absence, the negotiation, and round trips.

mod common;
use common::*;
use kaiws::deflate::{Offer, Params};
use kaiws::{Accepted, ClientHandshake, Config, HandshakeError as E, Kind, Role, Session};

const K: [u8; 4] = [0x37, 0xfa, 0x21, 0x3d];

fn cl(p: Params) -> Session {
    Session::with_deflate(Role::Client, Config::default(), p)
}
fn sv(p: Params) -> Session {
    Session::with_deflate(Role::Server, Config::default(), p)
}
fn text(s: &str) -> Ev {
    Ev::Message(Kind::Text, s.as_bytes().to_vec())
}

/// What a client receives, whole and an octet at a time.
fn gets(p: Params, frames: &str) -> Vec<Ev> {
    let f = hex(frames);
    let a = run(&mut cl(p), &f, f.len());
    let b = run(&mut cl(p), &f, 1);
    assert_eq!(a, b);
    assert!(a.1.is_none(), "{:?}", a.1);
    a.0
}

#[test]
fn rfc_7692_7_2_3_1_one_compressed_block() {
    let one = gets(Params::default(), "c1 07 f2 48 cd c9 c9 07 00");
    assert_eq!(one, [text("Hello")]);
    // The same message in two fragments.
    let two = gets(Params::default(), "41 03 f2 48 cd 80 04 c9 c9 07 00");
    assert_eq!(two, [text("Hello")]);
}

#[test]
fn rfc_7692_7_2_3_2_sharing_the_window() {
    // The first message, then the same text again. With context takeover the
    // second is 5 octets that point back at the first.
    let takeover = gets(
        Params::default(),
        "c1 07 f2 48 cd c9 c9 07 00 c1 05 f2 00 11 00 00",
    );
    assert_eq!(takeover, [text("Hello"), text("Hello")]);
    // With no context takeover the second is the first again.
    let p = Params {
        server_no_context_takeover: true,
        ..Params::default()
    };
    let fresh = gets(p, "c1 07 f2 48 cd c9 c9 07 00 c1 07 f2 48 cd c9 c9 07 00");
    assert_eq!(fresh, [text("Hello"), text("Hello")]);
    // And the pointing-back second one has nothing to point at when the
    // first was forgotten. miniz_oxide does not call that an error (zlib
    // does): what it points at reads as zeros, never the earlier message.
    let mut s = cl(p);
    let f = hex("c1 07 f2 48 cd c9 c9 07 00 c1 05 f2 00 11 00 00");
    let (evs, _) = run(&mut s, &f, f.len());
    assert_eq!(evs[0], text("Hello"));
    assert_eq!(evs[1], Ev::Message(Kind::Text, b"H\0\0\0\0".to_vec()));
}

#[test]
fn rfc_7692_7_2_3_3_to_5_other_blocks() {
    // An uncompressed block: RSV1 is set all the same.
    let stored = gets(Params::default(), "c1 0b 00 05 00 fa ff 48 65 6c 6c 6f 00");
    assert_eq!(stored, [text("Hello")]);
    // BFINAL set on the block, and a message after it that still sees the window.
    let fin = gets(
        Params::default(),
        "c1 08 f3 48 cd c9 c9 07 00 00 c1 07 f2 48 cd c9 c9 07 00",
    );
    assert_eq!(fin, [text("Hello"), text("Hello")]);
    // Two blocks in one message: "He", an empty stored block, "llo".
    let two = gets(
        Params::default(),
        "c1 0d f2 48 05 00 00 00 ff ff ca c9 c9 07 00",
    );
    assert_eq!(two, [text("Hello")]);
}

#[test]
fn a_final_block_ends_a_stream_not_the_message_or_the_window() {
    // "He" in a final block, then "llo": one message, "Hello" (zlib gives it).
    let evs = gets(Params::default(), "c1 09 f3 48 05 00 ca c9 c9 07 00");
    assert_eq!(evs, [text("Hello")]);
    // A final block with one more octet after it (the 00 of a stored block
    // header, left by the RFC 7692 7.2.3.4 example): that octet and the tail
    // are read after it.
    let evs = gets(Params::default(), "c1 08 f3 48 cd c9 c9 07 00 00");
    assert_eq!(evs, [text("Hello")]);
    // And the window it built is still there: the next message points back.
    let evs = gets(
        Params::default(),
        "c1 08 f3 48 cd c9 c9 07 00 00 c1 05 f2 00 11 00 00",
    );
    assert_eq!(evs, [text("Hello"), text("Hello")]);
    // Several final blocks in one message: "He" and "llo" in two, then "Hello".
    let evs = gets(Params::default(), "c1 09 f3 48 05 00 cb c9 c9 07 00");
    assert_eq!(evs, [text("Hello")]);
    // And an empty final block (03 00) after the last, twice.
    let evs = gets(Params::default(), "c1 0b f3 48 cd c9 c9 07 00 03 00 03 00");
    assert_eq!(evs, [text("Hello")]);
    // With no context takeover agreed, the window is gone after each message.
    let p = Params {
        server_no_context_takeover: true,
        ..Params::default()
    };
    let f = hex("c1 08 f3 48 cd c9 c9 07 00 00 c1 05 f2 00 11 00 00");
    let (evs, _) = run(&mut cl(p), &f, f.len());
    assert_eq!(evs[0], text("Hello"));
    assert_eq!(evs[1], Ev::Message(Kind::Text, b"H\0\0\0\0".to_vec()));
}

#[test]
fn a_payload_that_ends_in_a_final_block_needs_no_tail() {
    // The no-tail path: nothing follows the final block.
    let one = "c1 07 f3 48 cd c9 c9 07 00";
    assert_eq!(gets(Params::default(), one), [text("Hello")]);
    // The window is kept for the next message, which points back at it.
    let two = format!("{one} c1 05 f2 00 11 00 00");
    assert_eq!(
        gets(Params::default(), &two),
        [text("Hello"), text("Hello")]
    );
    // Under no context takeover the window is gone: the same pair reads the
    // second as H and zeros.
    let p = Params {
        server_no_context_takeover: true,
        ..Params::default()
    };
    let f = hex(&two);
    let (evs, fail) = run(&mut cl(p), &f, f.len());
    assert!(fail.is_none());
    assert_eq!(
        evs,
        [
            text("Hello"),
            Ev::Message(Kind::Text, b"H\0\0\0\0".to_vec())
        ]
    );
    // An octet that is not a block after the final one: not valid deflate (1007).
    let f = hex("c1 08 f3 48 cd c9 c9 07 00 ff");
    let (evs, fail) = run(&mut cl(Params::default()), &f, f.len());
    assert!(evs.is_empty());
    let fail = fail.unwrap();
    assert_eq!((fail.code, fail.why), (1007, kaiws::Why::BadDeflate));
}

#[test]
fn rfc_7692_7_2_3_6_an_empty_final_fragment() {
    // The first fragment is a sync-flushed part (its tail kept), the last is
    // one empty stored block.
    let evs = gets(
        Params::default(),
        "41 0b f2 48 cd c9 c9 07 00 00 00 ff ff 80 01 00",
    );
    assert_eq!(evs, [text("Hello")]);
}

#[test]
fn what_we_send_is_the_rfcs_bytes() {
    // The examples, as a server sends them (no mask).
    let mut s = sv(Params::default());
    let mut out = vec![];
    s.text(&mut out, "Hello", K).unwrap();
    s.text(&mut out, "Hello", K).unwrap();
    assert_eq!(out, hex("c1 07 f2 48 cd c9 c9 07 00 c1 05 f2 00 11 00 00"));
    // With no context takeover agreed it is the first one twice.
    let p = Params {
        server_no_context_takeover: true,
        ..Params::default()
    };
    let (mut s, mut out) = (sv(p), vec![]);
    s.text(&mut out, "Hello", K).unwrap();
    s.text(&mut out, "Hello", K).unwrap();
    assert_eq!(
        out,
        hex("c1 07 f2 48 cd c9 c9 07 00 c1 07 f2 48 cd c9 c9 07 00")
    );
    // Fragments keep the stream's flush points, the last loses the tail.
    let (mut s, mut out) = (sv(Params::default()), vec![]);
    s.fragment(&mut out, Kind::Text, false, b"Hello", K)
        .unwrap();
    s.fragment(&mut out, Kind::Text, true, b"", K).unwrap();
    assert_eq!(out, hex("41 0b f2 48 cd c9 c9 07 00 00 00 ff ff 80 01 00"));
}

#[test]
fn context_takeover_and_the_reset_without_it() {
    let line = "the quick brown fox jumps over the lazy dog; ".repeat(8);
    let sizes = |p: Params| {
        let (mut s, mut out) = (cl(p), vec![]);
        let mut sizes = vec![];
        for _ in 0..3 {
            let before = out.len();
            s.text(&mut out, &line, K).unwrap();
            sizes.push(out.len() - before);
        }
        (sizes, out)
    };
    let (kept, kept_wire) = sizes(Params::default());
    let none = Params {
        client_no_context_takeover: true,
        ..Params::default()
    };
    let (alone, alone_wire) = sizes(none);
    // Each message alone costs the same; with takeover later ones are shorter.
    assert_eq!(alone[0], alone[1]);
    assert_eq!(alone[1], alone[2]);
    assert_eq!(kept[0], alone[0]);
    assert!(kept[1] < kept[0] / 2, "{kept:?}");
    // The server reads both, with the matching setting.
    for (p, wire) in [(Params::default(), &kept_wire), (none, &alone_wire)] {
        let (evs, f) = run(&mut sv(p), wire, 7);
        assert!(f.is_none());
        assert_eq!(evs, vec![text(&line); 3]);
    }
    // Reading the takeover stream as if each message stood alone does not give
    // the text back: the second points back at the first, which was forgotten.
    let (evs, _) = run(&mut sv(none), &kept_wire, 1000);
    assert!(evs.len() < 3 || evs[1] != text(&line));
    // Reading the stand-alone stream with takeover is fine: nothing points back.
    assert!(
        run(&mut sv(Params::default()), &alone_wire, 1000)
            .1
            .is_none()
    );
}

#[test]
fn round_trips_in_both_directions_and_in_pieces() {
    let mut seed = 0x1234_5678_9abc_def0u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for p in [
        Params::default(),
        Params {
            client_no_context_takeover: true,
            server_no_context_takeover: true,
            server_max_window_bits: Some(9),
        },
    ] {
        let (mut c, mut s) = (cl(p), sv(p));
        for round in 0..60 {
            let n = (next() % 3000) as usize;
            let mut data: Vec<u8> = (0..n)
                .map(|_| {
                    if next() % 3 == 0 {
                        next() as u8
                    } else {
                        b'a' + (next() % 4) as u8
                    }
                })
                .collect();
            let as_text = round % 2 == 0;
            if as_text {
                data = String::from_utf8_lossy(&data).into_owned().into_bytes();
            }
            let (mut up, mut down) = (vec![], vec![]);
            let pieces = 1 + (next() % 4) as usize;
            let step = data.len() / pieces + 1;
            let kind = if as_text { Kind::Text } else { Kind::Binary };
            if as_text {
                // Pieces of text must cut on character boundaries.
                let t = std::str::from_utf8(&data).unwrap();
                let mut at = 0;
                while at < t.len() {
                    let mut e = (at + step).min(t.len());
                    while !t.is_char_boundary(e) {
                        e += 1;
                    }
                    let fin = e == t.len();
                    c.fragment(&mut up, kind, fin, &t.as_bytes()[at..e], K)
                        .unwrap();
                    s.fragment(&mut down, kind, fin, &t.as_bytes()[at..e], K)
                        .unwrap();
                    at = e;
                }
                if t.is_empty() {
                    c.fragment(&mut up, kind, true, b"", K).unwrap();
                    s.fragment(&mut down, kind, true, b"", K).unwrap();
                }
            } else {
                for (i, ch) in data.chunks(step).enumerate() {
                    let fin = (i + 1) * step >= data.len();
                    c.fragment(&mut up, kind, fin, ch, K).unwrap();
                    s.fragment(&mut down, kind, fin, ch, K).unwrap();
                }
                if data.is_empty() {
                    c.fragment(&mut up, kind, true, b"", K).unwrap();
                    s.fragment(&mut down, kind, true, b"", K).unwrap();
                }
            }
            let chunk = 1 + (next() % 50) as usize;
            let (e, f) = run(&mut s, &up, chunk);
            assert!(f.is_none(), "{f:?}");
            assert_eq!(e, [Ev::Message(kind, data.clone())], "up {round}");
            let (e, f) = run(&mut c, &down, chunk);
            assert!(f.is_none(), "{f:?}");
            assert_eq!(e, [Ev::Message(kind, data)], "down {round}");
        }
    }
}

// ---- the negotiation ----

fn handshake(offer: Offer) -> (ClientHandshake, String) {
    let (h, req) =
        ClientHandshake::with_deflate("example.com", "/c", *b"the sample nonce", &[], offer)
            .unwrap();
    (h, String::from_utf8(req).unwrap())
}

fn reply(ext: &[&str]) -> Vec<u8> {
    let mut s = String::from(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n",
    );
    for e in ext {
        s.push_str(&format!("Sec-WebSocket-Extensions: {e}\r\n"));
    }
    s.push_str("\r\n");
    s.into_bytes()
}

fn answer(offer: Offer, ext: &[&str]) -> Result<Option<Params>, E> {
    let (mut h, _) = handshake(offer);
    h.check(&reply(ext)).map(|a| a.unwrap().deflate)
}

#[test]
fn the_offer_on_the_wire() {
    let (_, r) = handshake(Offer::default());
    assert!(
        r.contains("\r\nSec-WebSocket-Extensions: permessage-deflate\r\n"),
        "{r}"
    );
    let all = Offer {
        client_no_context_takeover: true,
        server_no_context_takeover: true,
        server_max_window_bits: Some(10),
    };
    let (_, r) = handshake(all);
    assert!(
        r.contains(
            "Sec-WebSocket-Extensions: permessage-deflate; client_no_context_takeover; \
             server_no_context_takeover; server_max_window_bits=10\r\n"
        ),
        "{r}"
    );
    // The window we would compress with is never offered: it cannot be held.
    assert!(!r.contains("client_max_window_bits"));
    // No offer, no header.
    let (_, r) = ClientHandshake::new("h", "/", [0; 16], &[]).unwrap();
    assert!(!String::from_utf8(r).unwrap().contains("Extensions"));
    for bits in [0, 7, 16, 255] {
        let o = Offer {
            server_max_window_bits: Some(bits),
            ..Offer::default()
        };
        assert!(matches!(
            ClientHandshake::with_deflate("h", "/", [0; 16], &[], o),
            Err(E::BadOffer)
        ));
    }
}

#[test]
fn the_answers_that_are_taken() {
    let o = Offer::default();
    assert_eq!(answer(o, &[]), Ok(None));
    assert_eq!(
        answer(o, &["permessage-deflate"]),
        Ok(Some(Params::default()))
    );
    assert_eq!(
        answer(o, &["Permessage-Deflate"]),
        Ok(Some(Params::default()))
    );
    // The server may add either no-context-takeover and a window, unasked.
    let p = answer(
        o,
        &[
            "permessage-deflate; server_no_context_takeover; client_no_context_takeover; server_max_window_bits=8",
        ],
    );
    assert_eq!(
        p,
        Ok(Some(Params {
            client_no_context_takeover: true,
            server_no_context_takeover: true,
            server_max_window_bits: Some(8),
        }))
    );
    // A quoted value, and extra white space; and a window at or under the
    // one offered.
    let o = Offer {
        server_max_window_bits: Some(12),
        ..o
    };
    for v in ["12", "\"12\"", "9"] {
        let r = answer(
            o,
            &[&format!(
                "permessage-deflate ;  server_max_window_bits = {v}"
            )],
        );
        assert!(r.is_ok(), "{v}: {r:?}");
    }
    // The accepted parameters reach the session through `Accepted`.
    let (mut h, _) = handshake(o);
    let a: Accepted = h
        .check(&reply(&["permessage-deflate; server_max_window_bits=10"]))
        .unwrap()
        .unwrap();
    assert_eq!(a.deflate.unwrap().server_max_window_bits, Some(10));
}

#[test]
fn the_answers_that_are_refused() {
    let o = Offer {
        server_max_window_bits: Some(12),
        ..Offer::default()
    };
    let p = "permessage-deflate";
    // Window bits: 0, 7, 16, text, empty, a sign, leading zero, too long.
    for v in [
        "0", "7", "16", "abc", "", "+9", "09", "100", "1 2", "\"9", "9\"", "-9", "13",
    ] {
        let r = answer(o, &[&format!("{p}; server_max_window_bits={v}")]);
        assert_eq!(r, Err(E::BadDeflateParams), "{v:?}");
    }
    for bad in [
        // client_max_window_bits was not offered, and cannot be honoured.
        "permessage-deflate; client_max_window_bits",
        "permessage-deflate; client_max_window_bits=15",
        "permessage-deflate; client_max_window_bits=10",
        // A parameter twice, one that is unknown, one with a value it may not
        // have, one without the value it needs.
        "permessage-deflate; server_no_context_takeover; server_no_context_takeover",
        "permessage-deflate; client_no_context_takeover; client_no_context_takeover",
        "permessage-deflate; server_max_window_bits=9; server_max_window_bits=9",
        "permessage-deflate; level=9",
        "permessage-deflate; server_no_context_takeover=1",
        "permessage-deflate; server_max_window_bits",
        "permessage-deflate; ;",
        "permessage-deflate;",
    ] {
        assert_eq!(answer(o, &[bad]), Err(E::BadDeflateParams), "{bad}");
    }
    // Not one permessage-deflate element: another extension, two, or twice.
    for bad in [
        &["x-foo"][..],
        &["permessage-deflate, permessage-deflate"],
        &["permessage-deflate", "permessage-deflate"],
        &["permessage-deflate, x-foo"],
        &["x-foo, permessage-deflate"],
        &["permessage-deflate-2"],
    ] {
        assert_eq!(answer(o, bad), Err(E::ExtensionNotOffered), "{bad:?}");
    }
    // Not offered at all: permessage-deflate by name is refused, as before.
    let (mut h, _) = ClientHandshake::new("h", "/", *b"the sample nonce", &[]).unwrap();
    assert_eq!(
        h.check(&reply(&["permessage-deflate"])),
        Err(E::ExtensionRefused)
    );
}

#[test]
fn a_negotiated_session_is_the_one_the_answer_describes() {
    let o = Offer {
        client_no_context_takeover: true,
        ..Offer::default()
    };
    let p = answer(o, &["permessage-deflate; client_no_context_takeover"])
        .unwrap()
        .unwrap();
    let (mut c, mut s) = (cl(p), sv(p));
    let (mut up, mut down) = (vec![], vec![]);
    for _ in 0..3 {
        c.text(&mut up, "same same same same", K).unwrap();
        s.text(&mut down, "same same same same", K).unwrap();
    }
    let want = vec![text("same same same same"); 3];
    assert_eq!(run(&mut s, &up, 5), (want.clone(), None));
    assert_eq!(run(&mut c, &down, 5), (want, None));
    // Settings that do not match are seen in the events, not only in a failure:
    // a server that kept the window reads a client that started over, but not
    // the other way round.
    let kept = Params::default();
    let (mut c, mut s) = (cl(p), sv(kept));
    let mut up = vec![];
    for _ in 0..3 {
        c.text(&mut up, "same same same same", K).unwrap();
    }
    assert_eq!(run(&mut s, &up, 9).0, vec![text("same same same same"); 3]);
    let (mut c, mut s) = (cl(kept), sv(p));
    let mut up = vec![];
    for _ in 0..3 {
        c.text(&mut up, "same same same same", K).unwrap();
    }
    let (evs, _) = run(&mut s, &up, 9);
    assert!(evs.len() < 3 || evs[1] != text("same same same same"));
}

#[test]
fn an_offered_client_no_context_takeover_binds_the_client_whatever_the_answer_says() {
    // RFC 7692 7.1.1.2: offering it is the client's promise.
    let o = Offer {
        client_no_context_takeover: true,
        ..Offer::default()
    };
    let p = answer(o, &["permessage-deflate"]).unwrap().unwrap();
    assert_eq!(
        p,
        Params {
            client_no_context_takeover: true,
            ..Params::default()
        }
    );
    // Not the server's: it is only what the answer says.
    let o = Offer {
        server_no_context_takeover: true,
        ..Offer::default()
    };
    assert_eq!(
        answer(o, &["permessage-deflate"]),
        Ok(Some(Params::default()))
    );
    // Two equal messages from that client are the same size on the wire.
    let (mut c, mut up) = (cl(p), vec![]);
    let mut sizes = vec![];
    for _ in 0..2 {
        let before = up.len();
        c.text(&mut up, "the same words again and again", K)
            .unwrap();
        sizes.push(up.len() - before);
    }
    assert_eq!(sizes[0], sizes[1]);
    // And a server that was told so reads them.
    assert!(run(&mut sv(p), &up, 7).1.is_none());
}

#[test]
fn an_answer_may_have_empty_list_elements_and_quoted_pairs() {
    let o = Offer::default();
    let ok = |lines: &[&str]| answer(o, lines);
    let want = Ok(Some(Params::default()));
    assert_eq!(ok(&["permessage-deflate,"]), want);
    assert_eq!(ok(&[",permessage-deflate"]), want);
    assert_eq!(ok(&[", ,permessage-deflate, ,"]), want);
    assert_eq!(ok(&["", "permessage-deflate"]), want);
    // An answer with no element at all is no extension: the server declined.
    assert_eq!(ok(&[""]), Ok(None));
    assert_eq!(ok(&[",", " "]), Ok(None));
    assert_eq!(ok(&[", "]), Ok(None));
    // The same when nothing was offered: no extension at all, not one not offered.
    for lines in [&[""][..], &[", "], &[",", " "]] {
        let (mut h, _) = ClientHandshake::new("h", "/", *b"the sample nonce", &[]).unwrap();
        let a = h.check(&reply(lines)).unwrap().unwrap();
        assert_eq!(a.deflate, None, "{lines:?}");
    }
    // A quoted string may escape any character.
    let bits = |v: &str| {
        answer(
            o,
            &[&format!("permessage-deflate; server_max_window_bits={v}")],
        )
        .map(|p| p.unwrap().server_max_window_bits)
    };
    assert_eq!(bits("\"10\""), Ok(Some(10)));
    assert_eq!(bits("\"\\1\\0\""), Ok(Some(10)));
    assert_eq!(bits("\"1\\0\""), Ok(Some(10)));
    for bad in [
        "\"\\\"",
        "\"1\\\"",
        "\"\\0\\9\"",
        "\"\"",
        "\"1\\2\\3\"",
        "\"\\\\\"",
    ] {
        assert_eq!(bits(bad), Err(E::BadDeflateParams), "{bad}");
    }
    // Two elements are still two.
    assert_eq!(
        ok(&["permessage-deflate, permessage-deflate"]),
        Err(E::ExtensionNotOffered)
    );
}

#[test]
fn a_server_compresses_within_the_window_it_announced() {
    // With less than the full window the compressor only matches at distance 1
    // (runs), so a text with no runs does not shrink; with the full window it
    // does. The client reads both.
    let line = "the quick brown fox jumps over the lazy dog. ".repeat(20);
    let sized = |bits: Option<u8>| {
        let p = Params {
            server_max_window_bits: bits,
            ..Params::default()
        };
        let (mut s, mut out) = (sv(p), vec![]);
        s.text(&mut out, &line, K).unwrap();
        let (evs, f) = run(&mut cl(p), &out, 100);
        assert!(f.is_none());
        assert_eq!(evs, [text(&line)]);
        out.len()
    };
    let full = sized(None);
    assert_eq!(sized(Some(15)), full);
    assert!(sized(Some(9)) > 3 * full, "{} {}", sized(Some(9)), full);
    assert!(sized(Some(13)) > 3 * full);
    assert!(sized(Some(8)) > 3 * full);
    // A client never offered one, so it compresses with the whole window
    // whatever the answer said about the server's.
    let p = Params {
        server_max_window_bits: Some(9),
        ..Params::default()
    };
    let (mut c, mut out) = (cl(p), vec![]);
    c.text(&mut out, &line, K).unwrap();
    let mut plain = vec![];
    sv(Params::default()).text(&mut plain, &line, K).unwrap();
    assert!(out.len() < 3 * plain.len());
}
