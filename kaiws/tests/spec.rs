//! The RFC's own examples, byte for byte: FIPS 180 SHA-1, RFC 4648 base64,
//! RFC 6455 section 1.3 and the frames of section 5.7.

mod common;
use common::*;
use kaiws::sha1::{Sha1, sha1};
use kaiws::{ClientHandshake, Kind, base64, frame};

fn h(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn sha1_fips_180_vectors() {
    assert_eq!(h(&sha1(b"abc")), "a9993e364706816aba3e25717850c26c9cd0d89d");
    assert_eq!(h(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
    let two = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
    assert_eq!(h(&sha1(two)), "84983e441c3bd26ebaae4aa1f95129e5e54670f1");
    // A million 'a', in pieces that straddle the 64-octet blocks.
    let mut s = Sha1::new();
    let a = [b'a'; 1000];
    for _ in 0..1000 {
        s.update(&a);
    }
    assert_eq!(h(&s.finish()), "34aa973cd4c4daa4f61eeb2bdbad27316534016f");
    let mut s = Sha1::new();
    for _ in 0..100_000 {
        s.update(b"aaaaaaaaaa");
    }
    assert_eq!(h(&s.finish()), "34aa973cd4c4daa4f61eeb2bdbad27316534016f");
}

#[test]
fn sha1_digests_at_the_padding_boundaries() {
    // From an independent implementation (Python hashlib): `n` times 'a'.
    for (n, digest) in [
        (55, "c1c8bbdc22796e28c0e15163d20899b65621d65a"),
        (63, "03f09f5b158a7a8cdad920bddc29b81c18a551f5"),
        (64, "0098ba824b5c16427bd7a1122a5a442a25ec644d"),
        (119, "ee971065aaa017e0632a8ca6c77bb3bf8b1dfc56"),
    ] {
        assert_eq!(h(&sha1(&vec![b'a'; n])), digest, "{n} octets");
    }
}

#[test]
fn sha1_pieces_equal_whole_at_every_split() {
    let data: Vec<u8> = (0..300u32).map(|i| (i * 7 + 3) as u8).collect();
    let whole = sha1(&data);
    for cut in 0..=data.len() {
        let mut s = Sha1::new();
        s.update(&data[..cut]);
        s.update(&data[cut..]);
        assert_eq!(s.finish(), whole, "cut {cut}");
    }
    // The lengths around the padding boundary (55, 56, 63, 64 octets).
    for n in [55, 56, 57, 63, 64, 65, 119, 120] {
        let mut s = Sha1::new();
        for b in &data[..n] {
            s.update(&[*b]);
        }
        assert_eq!(s.finish(), sha1(&data[..n]), "len {n}");
    }
}

#[test]
fn base64_rfc_4648_vectors() {
    for (raw, enc) in [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ] {
        let mut v = vec![];
        base64::encode(raw.as_bytes(), &mut v);
        assert_eq!(v, enc.as_bytes());
        assert_eq!(base64::decode(enc.as_bytes()).unwrap(), raw.as_bytes());
    }
    // Strict: no stray characters, padding only at the end, no spare bits.
    for bad in [
        "Zg=", "Zg", "Z===", "=Zg=", "Zh==", "Zm9=", "Zm9v====", "Zg==Zg==", "Zm 9", "Zm9\n",
    ] {
        assert_eq!(base64::decode(bad.as_bytes()), None, "{bad:?}");
    }
    // Every length round trips.
    for n in 0..40u8 {
        let d: Vec<u8> = (0..n).map(|i| i.wrapping_mul(37)).collect();
        let mut v = vec![];
        base64::encode(&d, &mut v);
        assert_eq!(base64::decode(&v).unwrap(), d);
    }
}

#[test]
fn rfc_6455_section_1_3_handshake() {
    assert_eq!(
        &kaiws::accept_key(b"dGhlIHNhbXBsZSBub25jZQ==")[..],
        b"s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
    );
    let (mut hs, req) = ClientHandshake::new(
        "server.example.com",
        "/chat",
        *b"the sample nonce",
        &["chat", "superchat"],
    )
    .unwrap();
    assert_eq!(
        String::from_utf8(req).unwrap(),
        "GET /chat HTTP/1.1\r\nHost: server.example.com\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\nSec-WebSocket-Protocol: chat, superchat\r\n\r\n"
    );
    let reply = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
                 Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\nSec-WebSocket-Protocol: chat\r\n\r\n";
    let a = hs.check(reply.as_bytes()).unwrap().unwrap();
    assert_eq!(a.consumed, reply.len());
    assert_eq!(a.subprotocol.as_deref(), Some("chat"));
    // Frames that follow in the same read are not consumed.
    let mut more = reply.as_bytes().to_vec();
    more.extend_from_slice(&[0x81, 0x00]);
    assert_eq!(hs.check(&more).unwrap().unwrap().consumed, reply.len());
    // The reply cut anywhere short of its end is "more needed".
    for n in 0..reply.len() {
        assert_eq!(hs.check(&reply.as_bytes()[..n]), Ok(None), "{n}");
    }
}

fn client_frame(fin: bool, op: u8, p: &[u8]) -> Vec<u8> {
    let mut v = vec![];
    frame::write(&mut v, fin, op, p, Some(K));
    v
}

#[test]
fn rfc_6455_section_5_7_frames_encode_byte_for_byte() {
    let mut v = vec![];
    frame::write(&mut v, true, frame::TEXT, b"Hello", None);
    assert_eq!(v, hex("81 05 48 65 6c 6c 6f"));
    assert_eq!(
        client_frame(true, frame::TEXT, b"Hello"),
        hex("81 85 37 fa 21 3d 7f 9f 4d 51 58")
    );
    let mut v = vec![];
    frame::write(&mut v, false, frame::TEXT, b"Hel", None);
    frame::write(&mut v, true, frame::CONTINUATION, b"lo", None);
    assert_eq!(v, hex("01 03 48 65 6c 80 02 6c 6f"));
    let mut v = vec![];
    frame::write(&mut v, true, frame::PING, b"Hello", None);
    assert_eq!(v, hex("89 05 48 65 6c 6c 6f"));
    assert_eq!(
        client_frame(true, frame::PONG, b"Hello"),
        hex("8a 85 37 fa 21 3d 7f 9f 4d 51 58")
    );
    // 256 octets: the 16-bit length; 65536: the 64-bit one.
    let mut v = vec![];
    frame::write(&mut v, true, frame::BINARY, &[0; 256], None);
    assert_eq!(&v[..4], &hex("82 7e 01 00")[..]);
    assert_eq!(v.len(), 4 + 256);
    let mut v = vec![];
    frame::write(&mut v, true, frame::BINARY, &vec![0; 65_536], None);
    assert_eq!(&v[..10], &hex("82 7f 00 00 00 00 00 01 00 00")[..]);
    assert_eq!(v.len(), 10 + 65_536);
    // The edges of the forms: 125, 126, 65535.
    for (n, head) in [
        (125, "82 7d"),
        (126, "82 7e 00 7e"),
        (65_535, "82 7e ff ff"),
    ] {
        let mut v = vec![];
        frame::write(&mut v, true, frame::BINARY, &vec![1; n], None);
        assert_eq!(&v[..head.len() / 3 + 1], &hex(head)[..], "{n}");
    }
}

#[test]
fn rfc_6455_section_5_7_frames_decode() {
    // From a server (unmasked) to a client.
    let mut c = client();
    let (evs, f) = run(&mut c, &hex("81 05 48 65 6c 6c 6f"), 100);
    assert_eq!(
        (evs, f),
        (vec![Ev::Message(Kind::Text, b"Hello".to_vec())], None)
    );
    let mut c = client();
    let (evs, _) = run(&mut c, &hex("01 03 48 65 6c 80 02 6c 6f"), 100);
    assert_eq!(evs, vec![Ev::Message(Kind::Text, b"Hello".to_vec())]);
    let mut c = client();
    let (evs, _) = run(&mut c, &hex("89 05 48 65 6c 6c 6f"), 100);
    assert_eq!(evs, vec![Ev::Ping(b"Hello".to_vec())]);
    let mut big = hex("82 7e 01 00");
    big.extend((0..256).map(|i| i as u8));
    let mut c = client();
    let (evs, _) = run(&mut c, &big, 100);
    assert_eq!(
        evs,
        vec![Ev::Message(
            Kind::Binary,
            (0..256).map(|i| i as u8).collect()
        )]
    );
    let mut big = hex("82 7f 00 00 00 00 00 01 00 00");
    big.extend(vec![9; 65_536]);
    let mut c = client();
    let (evs, _) = run(&mut c, &big, 4096);
    assert_eq!(evs, vec![Ev::Message(Kind::Binary, vec![9; 65_536])]);
    // From a client (masked) to a server.
    let mut s = server();
    let (evs, _) = run(&mut s, &hex("81 85 37 fa 21 3d 7f 9f 4d 51 58"), 100);
    assert_eq!(evs, vec![Ev::Message(Kind::Text, b"Hello".to_vec())]);
    let mut s = server();
    let (evs, _) = run(&mut s, &hex("8a 85 37 fa 21 3d 7f 9f 4d 51 58"), 1);
    assert_eq!(evs, vec![Ev::Pong(b"Hello".to_vec())]);
}

#[test]
fn a_session_writes_the_same_bytes() {
    let mut c = client();
    let mut v = vec![];
    c.text(&mut v, "Hello", K).unwrap();
    assert_eq!(v, hex("81 85 37 fa 21 3d 7f 9f 4d 51 58"));
    let mut s = server();
    let mut v = vec![];
    s.text(&mut v, "Hello", K).unwrap(); // a server ignores the key
    assert_eq!(v, hex("81 05 48 65 6c 6c 6f"));
    let mut v = vec![];
    s.fragment(&mut v, Kind::Text, false, b"Hel", K).unwrap();
    s.ping(&mut v, b"Hello", K).unwrap();
    s.fragment(&mut v, Kind::Text, true, b"lo", K).unwrap();
    assert_eq!(v, hex("01 03 48 65 6c 89 05 48 65 6c 6c 6f 80 02 6c 6f"));
    assert_eq!(s.text(&mut v, "x", K), Ok(()));
}
