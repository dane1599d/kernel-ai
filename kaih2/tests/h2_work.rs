//! Work for frames and the connection, counted in steps, never time; and noise.

mod common;
mod h2common;
use h2common::*;
use kaih2::frame;
use kaih2::{Config, Connection, Event, Failure, Handling, Role, Settings};

fn rng(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

/// Feed a byte stream the way a reader would: whole frames while there are
/// any, stopping at the first error. Returns the frames taken.
fn stream(c: &mut Connection, mut buf: &[u8]) -> usize {
    let mut n = 0;
    while let Ok(Some((f, used))) = frame::decode(buf, c.max_recv_frame()) {
        assert!(used >= frame::HEADER_LEN && used <= buf.len());
        buf = &buf[used..];
        n += 1;
        if let Err(Failure::Connection(_)) = c.recv(&f) {
            break;
        }
    }
    n
}

#[test]
fn each_frame_costs_one_step_and_a_settings_change_one_per_stream() {
    let mut s = server();
    let w0 = s.work();
    let mut v = vec![];
    for i in 0..1000u32 {
        frame::write_ping(&mut v, [0; 8], i % 2 == 0);
        frame::write_window_update(&mut v, 0, 1);
        frame::write_priority(
            &mut v,
            1,
            frame::Priority {
                dependency: 3,
                exclusive: false,
                weight: 0,
            },
        );
    }
    // PING acks, window updates that stay in range (the window cannot take
    // 1000: stop it before the cap).
    let n = stream(&mut s, &v);
    assert_eq!(n, 3000);
    assert_eq!(s.work() - w0, 3000);
    // 100 streams, then one SETTINGS with two entries that move the window.
    let mut s = server();
    for i in 0..100u32 {
        feed(&mut s, &headers(2 * i + 1, false, true, b"\x82")).unwrap();
    }
    let w = s.work();
    feed(&mut s, &settings_bytes(&[(4, 1000), (1, 0)])).unwrap();
    assert_eq!(
        s.work() - w,
        1 + 2 + 100,
        "the frame, the entries, the streams"
    );
    // The same without a window change visits no stream.
    let w = s.work();
    feed(&mut s, &settings_bytes(&[(4, 1000), (1, 5)])).unwrap();
    assert_eq!(s.work() - w, 1 + 2);
}

#[test]
fn the_stream_table_never_passes_its_cap_however_many_arrive() {
    let local = Settings {
        max_concurrent_streams: Some(10),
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
    s.initial_settings();
    feed(&mut s, &settings_bytes(&[])).unwrap();
    feed(&mut s, &ack_bytes()).unwrap();
    let w = s.work();
    let mut refused = 0;
    for i in 0..20_000u32 {
        match feed(&mut s, &headers(2 * i + 1, false, true, b"\x82")) {
            Ok(Event::Block {
                how: Handling::Refuse,
                ..
            }) => refused += 1,
            Ok(Event::Block { .. }) => {}
            e => panic!("{e:?}"),
        }
        assert!(s.streams() <= 10);
    }
    assert_eq!((refused, s.streams()), (19_990, 10));
    assert_eq!(s.work() - w, 20_000);
}

#[test]
fn a_flood_of_tiny_continuations_ends_at_the_frame_cap() {
    let cfg = Config {
        max_header_frames: 32,
        ..Config::default()
    };
    let mut s = Connection::new(Role::Server, cfg).unwrap();
    feed(&mut s, &settings_bytes(&[])).unwrap();
    let mut v = headers(1, false, false, b"\x82");
    for _ in 0..100_000 {
        v.extend_from_slice(&continuation(1, false, b"\x82"));
    }
    let w = s.work();
    let n = stream(&mut s, &v);
    assert_eq!(n, 33, "HEADERS, 31 CONTINUATIONs and the one refused");
    assert_eq!(s.work() - w, 33);
    assert!(s.block().len() <= 32);
}

#[test]
fn noise_never_panics_and_costs_a_step_a_frame() {
    let mut seed = 0x0DDB_1A5E_5EED_1234u64;
    for round in 0..3000 {
        let len = (rng(&mut seed) % 400) as usize;
        let mut b: Vec<u8> = (0..len).map(|_| rng(&mut seed) as u8).collect();
        // Make some of it look like frames: small lengths, known types.
        let mut i = 0;
        while i + 9 <= b.len() {
            if rng(&mut seed).is_multiple_of(2) {
                b[i] = 0;
                b[i + 1] = 0;
                b[i + 2] = (rng(&mut seed) % 16) as u8;
                b[i + 3] = (rng(&mut seed) % 11) as u8;
                b[i + 5] &= 0x00;
                b[i + 6] &= 0x00;
                b[i + 7] &= 0x00;
                b[i + 8] = (rng(&mut seed) % 7) as u8;
            }
            i += 9 + (rng(&mut seed) % 16) as usize;
        }
        for role in [Role::Server, Role::Client] {
            let mut c = Connection::new(role, Config::default()).unwrap();
            // Start past the first-frame rule half the time.
            if round % 2 == 0 {
                feed(&mut c, &settings_bytes(&[])).unwrap();
            }
            let frames = stream(&mut c, &b);
            // A step a frame, and a step a stream a SETTINGS visits.
            assert!(
                c.work() <= frames as u64 * (1 + c.streams() as u64) + 64,
                "{} steps",
                c.work()
            );
        }
    }
}

#[test]
fn mutated_conversations_never_panic() {
    // A real exchange, with octets flipped, dropped and added.
    let (mut s, mut c) = pair(defaults(), defaults());
    let id = c.open(false).unwrap();
    let mut good = vec![];
    frame::write_header_block(&mut good, id, &[0x82; 40], false, 16);
    frame::write_data(&mut good, id, b"body body", false, Some(5));
    frame::write_window_update(&mut good, id, 10);
    frame::write_ping(&mut good, [1; 8], false);
    frame::write_priority(
        &mut good,
        id,
        frame::Priority {
            dependency: 0,
            exclusive: true,
            weight: 9,
        },
    );
    frame::write_data(&mut good, id, b"", true, None);
    frame::write_goaway(&mut good, 1, kaih2::Code::NoError, b"x");
    assert!(stream(&mut s, &good) >= 7);
    let mut seed = 77u64;
    for _ in 0..4000 {
        let mut m = good.clone();
        for _ in 0..1 + rng(&mut seed) % 5 {
            let i = (rng(&mut seed) % m.len() as u64) as usize;
            match rng(&mut seed) % 4 {
                0 => m[i] ^= 1 << (rng(&mut seed) % 8),
                1 => m[i] = rng(&mut seed) as u8,
                2 => m.insert(i, rng(&mut seed) as u8),
                _ => {
                    m.remove(i);
                }
            }
        }
        let (mut s, mut c) = pair(defaults(), defaults());
        c.open(false).unwrap();
        let _ = &mut c;
        let w = s.work();
        let frames = stream(&mut s, &m);
        assert!(s.work() - w <= frames as u64 + 3 * 100 + 64);
    }
}
