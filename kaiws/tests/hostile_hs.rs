//! A hostile server, opening handshake: the reply is checked against what was
//! asked, and every refusal is a named error.

use kaiws::HandshakeError as E;
use kaiws::{Accepted, ClientHandshake, MAX_HEAD, MAX_HEADERS};

fn hs(protocols: &[&str], extensions: &[&str]) -> ClientHandshake {
    ClientHandshake::new(
        "example.com",
        "/ws",
        *b"the sample nonce",
        protocols,
        extensions,
    )
    .unwrap()
    .0
}

/// A reply with the given header lines after the status line.
fn reply(status: &str, lines: &[&str]) -> Vec<u8> {
    let mut s = format!("HTTP/1.1 {status}\r\n");
    for l in lines {
        s.push_str(l);
        s.push_str("\r\n");
    }
    s.push_str("\r\n");
    s.into_bytes()
}

fn good<'a>(extra: &[&'a str]) -> Vec<&'a str> {
    let mut v = vec![
        "Upgrade: websocket",
        "Connection: Upgrade",
        "Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=",
    ];
    v.extend_from_slice(extra);
    v
}

fn check(h: &ClientHandshake, r: &[u8]) -> Result<Option<Accepted>, E> {
    // Whole, and cut into two reads: the same answer once all of it is there.
    let whole = h.check(r);
    for cut in [1, r.len() / 2, r.len() - 1] {
        let part = h.check(&r[..cut]);
        assert!(part == Ok(None) || part == whole, "{part:?} {whole:?}");
    }
    whole
}

#[test]
fn a_good_reply_and_the_ways_to_write_it() {
    let h = hs(&[], &[]);
    let a = check(&h, &reply("101 Switching Protocols", &good(&[])))
        .unwrap()
        .unwrap();
    assert_eq!((a.subprotocol, a.extensions.len()), (None, 0));
    // Names and tokens are not case sensitive; lists and spacing are allowed.
    let r = reply(
        "101",
        &[
            "UPGRADE:   WebSocket  ",
            "connection: keep-alive , Upgrade",
            "sec-websocket-accept:s3pPLMBiTxaQ9kYGzzhZRbK+xOo=",
            "Server: x",
            "Set-Cookie: \u{e9}",
        ],
    );
    assert!(check(&h, &r).unwrap().is_some());
}

#[test]
fn not_a_switch() {
    let h = hs(&[], &[]);
    for (st, code) in [
        ("200 OK", 200),
        ("301 Moved", 301),
        ("400 Bad Request", 400),
        ("426 Upgrade Required", 426),
        ("500", 500),
        ("100 Continue", 100),
    ] {
        assert_eq!(check(&h, &reply(st, &good(&[]))), Err(E::Status(code)));
    }
    for bad in [
        "HTTP/1.0 101 x\r\n\r\n",
        "HTTP/2 101\r\n\r\n",
        "http/1.1 101 x\r\n\r\n",
        "HTTP/1.1  101\r\n\r\n",
        "HTTP/1.1 1010\r\n\r\n",
        "HTTP/1.1 10\r\n\r\n",
        "HTTP/1.1 abc\r\n\r\n",
        "\r\n\r\n",
        "garbage\r\n\r\n",
        "HTTP/1.1 101x\r\n\r\n",
    ] {
        assert_eq!(check(&h, bad.as_bytes()), Err(E::Malformed), "{bad:?}");
    }
}

#[test]
fn the_upgrade_and_connection_tokens() {
    let h = hs(&[], &[]);
    let acc = "Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=";
    assert_eq!(
        check(&h, &reply("101", &["Connection: Upgrade", acc])),
        Err(E::MissingUpgrade)
    );
    assert_eq!(
        check(
            &h,
            &reply("101", &["Upgrade: h2c", "Connection: Upgrade", acc])
        ),
        Err(E::MissingUpgrade)
    );
    assert_eq!(
        check(
            &h,
            &reply("101", &["Upgrade: websockets", "Connection: Upgrade", acc])
        ),
        Err(E::MissingUpgrade)
    );
    assert_eq!(
        check(&h, &reply("101", &["Upgrade: websocket", acc])),
        Err(E::MissingConnection)
    );
    assert_eq!(
        check(
            &h,
            &reply(
                "101",
                &["Upgrade: websocket", "Connection: keep-alive", acc]
            )
        ),
        Err(E::MissingConnection)
    );
    assert_eq!(
        check(
            &h,
            &reply("101", &["Upgrade: websocket", "Connection: Upgraded", acc])
        ),
        Err(E::MissingConnection)
    );
}

#[test]
fn the_accept_value() {
    let h = hs(&[], &[]);
    let up = ["Upgrade: websocket", "Connection: Upgrade"];
    let with = |a: &str| {
        let mut v = up.to_vec();
        v.push(a);
        reply("101", &v)
    };
    assert_eq!(check(&h, &reply("101", &up)), Err(E::MissingAccept));
    for bad in [
        "Sec-WebSocket-Accept: ",
        "Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo",
        "Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOp=",
        "Sec-WebSocket-Accept: S3PPLMBITXAQ9KYGZZHZRBK+XOO=",
        "Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=x",
        "Sec-WebSocket-Accept: dGhlIHNhbXBsZSBub25jZQ==",
    ] {
        assert_eq!(check(&h, &with(bad)), Err(E::BadAccept), "{bad}");
    }
    // Two of them, even the same: refused.
    let mut v = good(&[]);
    v.push("Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    assert_eq!(check(&h, &reply("101", &v)), Err(E::DuplicateAccept));
    // Another key gives another accept value.
    let other = ClientHandshake::new("h", "/", [0; 16], &[], &[]).unwrap().0;
    assert_eq!(check(&other, &reply("101", &good(&[]))), Err(E::BadAccept));
}

#[test]
fn the_subprotocol() {
    let offered = hs(&["chat", "superchat"], &[]);
    let a = check(
        &offered,
        &reply("101", &good(&["Sec-WebSocket-Protocol: superchat"])),
    )
    .unwrap()
    .unwrap();
    assert_eq!(a.subprotocol.as_deref(), Some("superchat"));
    assert_eq!(
        check(&offered, &reply("101", &good(&[])))
            .unwrap()
            .unwrap()
            .subprotocol,
        None
    );
    for bad in [
        "video",
        "Chat",
        "chat, superchat",
        "chat superchat",
        "",
        "chat,",
        "chatx",
        "ch",
    ] {
        let line = format!("Sec-WebSocket-Protocol: {bad}");
        assert_eq!(
            check(&offered, &reply("101", &good(&[&line]))),
            Err(E::ProtocolNotOffered),
            "{bad:?}"
        );
    }
    // Two headers, even naming offered ones.
    let r = reply(
        "101",
        &good(&[
            "Sec-WebSocket-Protocol: chat",
            "Sec-WebSocket-Protocol: chat",
        ]),
    );
    assert_eq!(check(&offered, &r), Err(E::DuplicateProtocol));
    // Never offered any, and the server picks one.
    let none = hs(&[], &[]);
    assert_eq!(
        check(
            &none,
            &reply("101", &good(&["Sec-WebSocket-Protocol: chat"]))
        ),
        Err(E::ProtocolNotOffered)
    );
}

#[test]
fn the_extensions() {
    let none = hs(&[], &[]);
    assert_eq!(
        check(
            &none,
            &reply("101", &good(&["Sec-WebSocket-Extensions: x-foo"]))
        ),
        Err(E::ExtensionNotOffered)
    );
    let asked = hs(&[], &["x-foo; level=1", "x-bar"]);
    let ok = reply(
        "101",
        &good(&[
            "Sec-WebSocket-Extensions: x-bar; a=b, x-foo",
            "Sec-WebSocket-Extensions: x-foo",
        ]),
    );
    let a = check(&asked, &ok).unwrap().unwrap();
    assert_eq!(a.extensions, ["x-bar", "x-foo", "x-foo"]);
    for bad in [
        "x-baz",
        "x-fo",
        "x-foo2",
        "",
        "x-bar,,x-foo",
        "x-bar, x-baz; a=b",
        "X-FOO",
    ] {
        let line = format!("Sec-WebSocket-Extensions: {bad}");
        assert_eq!(
            check(&asked, &reply("101", &good(&[&line]))),
            Err(E::ExtensionNotOffered),
            "{bad:?}"
        );
    }
    // permessage-deflate is refused wherever it comes from.
    for line in [
        "Sec-WebSocket-Extensions: permessage-deflate",
        "Sec-WebSocket-Extensions: Permessage-Deflate; client_max_window_bits=15",
        "Sec-WebSocket-Extensions: x-foo, permessage-deflate",
    ] {
        assert_eq!(
            check(&asked, &reply("101", &good(&[line]))),
            Err(E::ExtensionRefused),
            "{line}"
        );
    }
    for offer in [
        "permessage-deflate",
        "permessage-deflate; client_max_window_bits",
        "PERMESSAGE-DEFLATE",
    ] {
        let r = ClientHandshake::new("h", "/", [0; 16], &[], &[offer]);
        assert_eq!(r.err(), Some(E::ExtensionRefused), "{offer}");
    }
}

#[test]
fn malformed_headers() {
    let h = hs(&[], &[]);
    let at = |i: usize, l: &str| {
        let mut v = good(&[]);
        v.insert(i, l);
        reply("101", &v)
    };
    for bad in [
        " folded: continuation",
        "\tfolded: continuation",
        "no colon here",
        "Name : value",
        ": value",
        "bad name: value",
        "x\0y: z",
        "Sec-WebSocket-Extensions\r: x",
    ] {
        assert_eq!(check(&h, &at(1, bad)), Err(E::Malformed), "{bad:?}");
    }
    // A bare LF is not a line end, and neither is a lone CR.
    let r = b"HTTP/1.1 101 x\r\nUpgrade: websocket\nConnection: Upgrade\r\nSec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\r\n";
    assert_eq!(check(&h, r), Err(E::Malformed));
    assert_eq!(
        check(&h, b"HTTP/1.1 101 x\nUpgrade: websocket\r\n\r\n"),
        Err(E::Malformed)
    );
}

#[test]
fn the_head_is_bounded() {
    let h = hs(&[], &[]);
    // Short of the cap with no end: wait. At the cap: refuse.
    assert_eq!(h.check(&vec![b'a'; MAX_HEAD - 1]), Ok(None));
    assert_eq!(h.check(&vec![b'a'; MAX_HEAD]), Err(E::TooLarge));
    assert_eq!(h.check(&vec![b'a'; 1 << 20]), Err(E::TooLarge));
    // The end past the cap is not seen.
    let mut r = reply("101", &good(&[]));
    r.splice(0..0, vec![b'a'; MAX_HEAD]);
    assert_eq!(h.check(&r), Err(E::TooLarge));
    // Many headers.
    let many: Vec<String> = (0..MAX_HEADERS).map(|i| format!("X-{i}: v")).collect();
    let mut v: Vec<&str> = good(&[]);
    v.extend(many.iter().map(String::as_str));
    assert_eq!(check(&h, &reply("101", &v)), Err(E::TooManyHeaders));
    let mut v: Vec<&str> = good(&[]);
    v.extend(many.iter().take(MAX_HEADERS - 3).map(String::as_str));
    assert!(check(&h, &reply("101", &v)).unwrap().is_some());
    // A long value that fits.
    let long = format!("X-Long: {}", "v".repeat(6000));
    assert!(check(&h, &reply("101", &good(&[&long]))).unwrap().is_some());
}

#[test]
fn the_request_cannot_be_made_to_say_more() {
    let ok = |h: &str, p: &str, pr: &[&str], ex: &[&str]| {
        ClientHandshake::new(h, p, [0; 16], pr, ex).err()
    };
    assert_eq!(ok("", "/", &[], &[]), Some(E::BadHost));
    for h in [
        "a b",
        "a\r\nX: y",
        "a/b",
        "a@b",
        "a#b",
        "a?b",
        "a\\b",
        "h\u{e9}",
    ] {
        assert_eq!(ok(h, "/", &[], &[]), Some(E::BadHost), "{h:?}");
    }
    assert_eq!(ok("[::1]:8080", "/", &[], &[]), None);
    for p in ["", "ws", "/a b", "/a\r\nX: y", "/\n", "/\0", "/\u{e9}"] {
        assert_eq!(ok("h", p, &[], &[]), Some(E::BadPath), "{p:?}");
    }
    assert_eq!(ok("h", "/a/b?c=d&e=f", &[], &[]), None);
    for p in ["", "a b", "a,b", "a\r\nX: y", "a;b", "a/b", "\u{e9}"] {
        assert_eq!(ok("h", "/", &[p], &[]), Some(E::BadProtocol), "{p:?}");
    }
    for e in [
        "", "x, y", "x\r\ny", "x\ny", "; a=b", "x y", "x\u{e9}", "x\0",
    ] {
        assert_eq!(ok("h", "/", &[], &[e]), Some(E::BadExtension), "{e:?}");
    }
    assert_eq!(ok("h", "/", &["a", "b-c"], &["x; a=\"b c\"", "y"]), None);
}

#[test]
fn random_damage_to_a_reply_never_panics() {
    let h = hs(&["chat"], &["x-foo"]);
    let base = reply(
        "101 Switching Protocols",
        &good(&[
            "Sec-WebSocket-Protocol: chat",
            "Sec-WebSocket-Extensions: x-foo",
        ]),
    );
    assert!(h.check(&base).unwrap().is_some());
    let mut seed = 0x1234_5678_9abc_def1_u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let (mut ok, mut err, mut more) = (0, 0, 0);
    for _ in 0..5000 {
        let mut r = base.clone();
        for _ in 0..1 + next() % 3 {
            let i = next() as usize % r.len();
            match next() % 3 {
                0 => r[i] = next() as u8,
                1 => r[i] ^= 1 << (next() % 8),
                _ => r.truncate(i + 1),
            }
        }
        match h.check(&r) {
            Ok(Some(a)) => {
                assert!(a.consumed <= r.len());
                ok += 1;
            }
            Ok(None) => more += 1,
            Err(_) => err += 1,
        }
    }
    assert!(ok > 50 && err > 500 && more > 50, "{ok} {err} {more}");
}
