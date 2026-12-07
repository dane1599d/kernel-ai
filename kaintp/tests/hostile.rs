//! A hostile server: every bad reply is a named error, never a panic.
mod common;
use common::*;
use kaintp::{Error, Kod, Query, Rules, Sample, SelectError, Span, Time, select};

fn now() -> Time {
    Time::unix(T0)
}

fn bad(edit: impl FnOnce(&mut Srv)) -> Result<Sample, Error> {
    let (mut q, b, got) = exchange(1, now(), 20, 40, edit);
    q.reply(&b, got, &rules())
}

#[test]
fn every_length_but_48_is_refused() {
    let (_, good, got) = exchange(1, now(), 20, 40, |_| {});
    for n in 0..=200usize {
        let mut q = Query::new(1, nonce(1), now()).unwrap();
        let mut b = good.clone();
        b.resize(n, 0xA5);
        let r = q.reply(&b, got, &rules());
        if n == 48 {
            assert!(r.is_ok());
        } else {
            assert_eq!(r, Err(Error::BadLength(n)));
        }
    }
    // A packet with an extension field or a MAC (68 or more octets).
    let mut b = good.clone();
    b.extend_from_slice(&[0; 20]);
    let mut q = Query::new(1, nonce(1), now()).unwrap();
    assert_eq!(q.reply(&b, got, &rules()), Err(Error::BadLength(68)));
}

#[test]
fn only_version_3_and_4_mode_4() {
    for v in 0..8u8 {
        let r = bad(|s| s.vn = v);
        if v == 3 || v == 4 {
            assert!(r.is_ok());
        } else {
            assert_eq!(r, Err(Error::BadVersion(v)));
        }
    }
    for m in 0..8u8 {
        let r = bad(|s| s.mode = m);
        if m == 4 {
            assert!(r.is_ok());
        } else {
            assert_eq!(r, Err(Error::BadMode(m)));
        }
    }
    // A client-mode echo of our own request is not a reply.
    let q = Query::new(1, nonce(1), now()).unwrap();
    let mut q2 = Query::new(1, nonce(1), now()).unwrap();
    assert_eq!(
        q2.reply(&q.packet(), now(), &rules()),
        Err(Error::BadMode(3))
    );
}

#[test]
fn the_origin_must_match_in_every_bit() {
    for bit in 0..64 {
        assert_eq!(
            bad(|s| s.origin ^= 1 << bit),
            Err(Error::OriginMismatch),
            "{bit}"
        );
    }
    assert_eq!(bad(|s| s.origin = 0), Err(Error::OriginMismatch));
    // The transmit time of a reply is not the origin.
    assert_eq!(bad(|s| s.origin = s.tx), Err(Error::OriginMismatch));
}

#[test]
fn kiss_o_death_needs_the_right_origin_to_count() {
    let r = bad(|s| {
        s.stratum = 0;
        s.refid = *b"DENY";
        s.origin ^= 1;
    });
    assert_eq!(r, Err(Error::OriginMismatch));
    // And a genuine one ends the query.
    let (mut q, b, got) = exchange(1, now(), 0, 40, |s| {
        s.stratum = 0;
        s.refid = *b"RATE";
    });
    assert_eq!(q.reply(&b, got, &rules()), Err(Error::Kod(Kod::Rate)));
    assert_eq!(q.reply(&b, got, &rules()), Err(Error::Replayed));
    // A reference id that is not text.
    assert_eq!(
        bad(|s| {
            s.stratum = 0;
            s.refid = [0xFF, 0, 1, 2];
        }),
        Err(Error::Kod(Kod::Other([0xFF, 0, 1, 2])))
    );
}

#[test]
fn strata_and_leap() {
    for st in 1..16u8 {
        assert!(bad(|s| s.stratum = st).is_ok());
    }
    for st in 16..=255u8 {
        assert_eq!(bad(|s| s.stratum = st), Err(Error::BadStratum(st)));
    }
    assert_eq!(bad(|s| s.li = 3), Err(Error::Unsynchronized));
}

#[test]
fn root_delay_and_dispersion_are_bounded() {
    assert!(bad(|s| s.root_delay = 0x0001_0000).is_ok()); // exactly 1 s
    assert_eq!(bad(|s| s.root_delay = 0x0001_0001), Err(Error::RootDelay));
    assert_eq!(bad(|s| s.root_delay = 0x8000_0000), Err(Error::RootDelay)); // negative
    assert_eq!(bad(|s| s.root_delay = 0xFFFF_FFFF), Err(Error::RootDelay));
    assert!(bad(|s| s.root_disp = 0x0001_0000).is_ok());
    assert_eq!(
        bad(|s| s.root_disp = 0x0001_0001),
        Err(Error::RootDispersion)
    );
    assert_eq!(
        bad(|s| s.root_disp = 0xFFFF_FFFF),
        Err(Error::RootDispersion)
    );
}

#[test]
fn zero_receive_or_transmit() {
    assert_eq!(bad(|s| s.rx = 0), Err(Error::ZeroTimestamp));
    assert_eq!(bad(|s| s.tx = 0), Err(Error::ZeroTimestamp));
    assert_eq!(bad(|s| (s.rx, s.tx) = (0, 0)), Err(Error::ZeroTimestamp));
}

#[test]
fn times_before_1970_and_before_the_floor() {
    for secs in [-1i64, -86_400, -300_000_000] {
        assert_eq!(
            bad(|s| {
                s.rx = Time::unix(secs).to_ntp();
                s.tx = Time::unix(secs).to_ntp();
            }),
            Err(Error::BeforeEpoch),
            "{secs}"
        );
    }
    // Local clock also at 1960: nearest era puts the server before 1970 too.
    let mut q = Query::new(1, nonce(1), Time::unix(-1_000_000_000)).unwrap();
    let s = Srv::honest(
        nonce(1),
        Time::unix(-1_000_000_000),
        Time::unix(-1_000_000_000),
    );
    assert_eq!(
        q.reply(
            &s.bytes(),
            Time::unix(-1_000_000_000),
            &Rules::new(Time::unix(0))
        ),
        Err(Error::BeforeEpoch)
    );
    // After 1970 but before the floor (a server that was never updated).
    assert_eq!(
        bad(|s| {
            s.rx = Time::unix(1_000_000_000).to_ntp();
            s.tx = Time::unix(1_000_000_000).to_ntp();
        }),
        Err(Error::BeforeFloor)
    );
    // Just at the floor is fine.
    let r = Rules::new(Time::unix(T0 + 1));
    let (mut q, b, got) = exchange(1, now(), 1000, 40, |_| {});
    assert!(q.reply(&b, got, &r).is_ok());
}

#[test]
fn a_server_more_than_half_an_era_away_reads_as_the_other_era() {
    // 70 years ahead on the wire is 66 years behind in the nearest era: a
    // time before 1970, refused.
    let far = T0 + 70 * 365 * 86_400;
    assert_eq!(
        bad(|s| {
            s.rx = Time::unix(far).to_ntp();
            s.tx = Time::unix(far).to_ntp();
        }),
        Err(Error::BeforeEpoch)
    );
}

#[test]
fn server_order_and_delay() {
    // Sent before received.
    let (mut q, b, got) = exchange(1, now(), 0, 40, |_| {});
    let mut s = Srv::honest(nonce(1), t(T0, 500), t(T0, 400));
    s.origin = nonce(1);
    assert_eq!(q.reply(&s.bytes(), got, &rules()), Err(Error::ServerOrder));
    let _ = b;
    // The server holds it longer than the round trip: negative delay.
    let mut q = Query::new(1, nonce(1), now()).unwrap();
    let s = Srv::honest(nonce(1), t(T0, 10), t(T0 + 3, 10));
    assert_eq!(
        q.reply(&s.bytes(), t(T0, 50), &rules()),
        Err(Error::BadDelay)
    );
    // A round trip over the bound.
    let mut q = Query::new(1, nonce(1), now()).unwrap();
    let s = Srv::honest(nonce(1), t(T0 + 3, 0), t(T0 + 3, 1));
    assert_eq!(
        q.reply(&s.bytes(), t(T0 + 6, 0), &rules()),
        Err(Error::TooSlow)
    );
    // At the bound is fine.
    let mut q = Query::new(1, nonce(1), now()).unwrap();
    let s = Srv::honest(nonce(1), t(T0 + 2, 0), t(T0 + 2, 0));
    assert!(q.reply(&s.bytes(), t(T0 + 5, 0), &rules()).is_ok());
}

#[test]
fn our_clock_going_backwards() {
    let mut q = Query::new(1, nonce(1), now()).unwrap();
    let s = Srv::honest(nonce(1), t(T0, 0), t(T0, 1));
    assert_eq!(
        q.reply(&s.bytes(), t(T0 - 1, 0), &rules()),
        Err(Error::ClockBackwards)
    );
}

#[test]
fn arithmetic_that_overflows_is_an_error() {
    let r = Rules::new(Time::unix(0));
    // The local clock at the ends of the range: no era fits.
    for ext in [i64::MAX, i64::MIN, i64::MAX - 5, i64::MIN + 5] {
        let mut q = Query::new(1, nonce(1), Time::unix(ext)).unwrap();
        let s = Srv::honest(nonce(1), Time::unix(T0), Time::unix(T0));
        let e = q.reply(&s.bytes(), Time::unix(ext), &r);
        assert!(
            matches!(
                e,
                Err(Error::Overflow | Error::BeforeEpoch | Error::BadDelay)
            ),
            "{ext}: {e:?}"
        );
    }
    // A local clock that jumped by a thousand years between send and receipt.
    let mut q = Query::new(1, nonce(1), Time::unix(-30_000_000_000)).unwrap();
    let s = Srv::honest(nonce(1), t(T0, 0), t(T0, 1));
    assert_eq!(q.reply(&s.bytes(), t(T0, 5), &r), Err(Error::Overflow));
    // Extremes of both ends.
    let mut q = Query::new(1, nonce(1), Time::unix(i64::MIN)).unwrap();
    assert_eq!(
        q.reply(&s.bytes(), Time::unix(i64::MAX), &r),
        Err(Error::Overflow)
    );
    // Span and time arithmetic report the limit instead of wrapping.
    assert!(
        Time::unix(i64::MAX)
            .checked_add(Span::from_secs(1))
            .is_none()
    );
    assert!(
        Time::unix(i64::MAX)
            .checked_sub(Time::unix(i64::MIN))
            .is_none()
    );
    assert!(Time::unix(0).checked_sub(Time::unix(1 << 33)).is_none());
}

#[test]
fn random_damage_never_panics_and_never_gives_a_bad_sample() {
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let r = rules();
    let (mut ok, mut err) = (0, 0);
    for i in 0..30_000u32 {
        let (_, good, got) = exchange(1, now(), 20, 40, |_| {});
        let mut b = good;
        for _ in 0..(next() % 5) {
            let at = (next() % 48) as usize;
            b[at] ^= 1 << (next() % 8);
        }
        let mut q = Query::new(1, nonce(1), now()).unwrap();
        // Also vary the receive time.
        let got = if i % 7 == 0 {
            Time::new(got.secs() + (next() % 10) as i64 - 5, next() as u32)
        } else {
            got
        };
        match q.reply(&b, got, &r) {
            Ok(s) => {
                ok += 1;
                assert!((1..16).contains(&s.stratum));
                assert!(!s.delay.is_negative() && s.delay <= r.max_delay);
                assert!(s.server_time >= r.floor);
                assert!(s.server_time.secs() >= 0);
                assert!(!s.root_distance.is_negative());
            }
            Err(_) => err += 1,
        }
    }
    assert!(ok > 1000 && err > 1000, "{ok} {err}");
}

#[test]
fn selection_edges() {
    let r = rules();
    assert_eq!(select(&[], &r), Err(SelectError::NoSamples));
    let many: Vec<Sample> = (0..65).map(|i| sample(i, 10)).collect();
    assert_eq!(select(&many, &r), Err(SelectError::TooMany));
    assert!(select(&many[..64], &r).is_ok());
    // The same server, 65 times, is one source.
    let one: Vec<Sample> = (0..65).map(|_| sample(1, 10)).collect();
    assert_eq!(select(&one, &r).unwrap().total, 1);
}

#[test]
fn liars_that_agree_with_each_other_are_the_limit() {
    // Three of five lying alike are a majority: this is what a majority is,
    // and why a big step is also held for a person. Honest 2 of 5 cannot win.
    let hour = 3_600_000;
    let s: Vec<Sample> = [hour, hour + 1, hour + 2, 0, 3]
        .iter()
        .enumerate()
        .map(|(i, &t)| sample(i as u32, t))
        .collect();
    let v = select(&s, &rules()).unwrap();
    assert_eq!(v.agree, 3);
    assert!(matches!(
        kaintp::decide(&v, 5, now(), &rules()),
        kaintp::Action::Step(_)
    ));
    // With the floor and cap, a lie of a day is still a step; the caller's
    // quorum and the configured count are what ask for more.
    let mut r = rules();
    r.quorum = 4;
    assert!(matches!(
        kaintp::decide(&v, 5, now(), &r),
        kaintp::Action::NeedsPerson(_)
    ));
}

#[test]
fn decide_edges() {
    let s = [sample(1, 5)];
    let v = select(&s, &rules()).unwrap();
    // The corrected time does not fit.
    assert_eq!(
        kaintp::decide(&v, 1, Time::new(i64::MAX, u32::MAX), &rules()),
        kaintp::Action::Overflow
    );
    // Floor above now: a small step back is refused.
    let v = select(&[sample(1, -50)], &rules()).unwrap();
    let mut r = rules();
    r.floor = Time::unix(T0);
    assert_eq!(kaintp::decide(&v, 1, now(), &r), kaintp::Action::BelowFloor);
    // A huge offset from the extremes of the range is held, not applied.
    let mut v = v;
    v.offset = Span::from_secs(i32::MIN);
    v.agree = 1;
    assert!(matches!(
        kaintp::decide(&v, 3, Time::unix(T0), &rules()),
        kaintp::Action::BelowFloor
    ));
}

fn liar(source: u32, theta_ms: i64) -> Sample {
    // A liar that claims the largest root delay and dispersion, so its
    // interval is as wide as it can be made.
    let (mut q, b, got) = exchange(source, now(), theta_ms, 40, |s| {
        s.root_delay = 0x0001_0000;
        s.root_disp = 0x0001_0000;
    });
    q.reply(&b, got, &rules()).unwrap()
}

#[test]
fn a_wide_liar_cannot_take_the_verdict() {
    // H1 at 0 ms, H2 at 30 ms, a liar at -1550 ms whose interval reaches
    // into the honest region: the liar's offset is outside it, so it is out.
    let s = [sample(1, 0), sample(2, 30), liar(3, -1550)];
    let v = select(&s, &rules()).unwrap();
    assert!(
        v.offset.as_nanos().abs() < 40_000_000,
        "{}",
        v.offset.as_nanos()
    );
    assert_eq!((v.agree, v.total), (2, 3));
    assert!(matches!(
        kaintp::decide(&v, 3, now(), &rules()),
        kaintp::Action::Slew(_)
    ));
    // Five servers: honest at 0, 30 and 35 ms, two liars at -1550 ms.
    let s = [
        sample(1, 0),
        sample(2, 30),
        sample(3, 35),
        liar(4, -1550),
        liar(5, -1550),
    ];
    let v = select(&s, &rules()).unwrap();
    assert!(
        v.offset.as_nanos().abs() < 40_000_000,
        "{}",
        v.offset.as_nanos()
    );
    assert_eq!((v.agree, v.total), (3, 5));
    // Every position of the liar among three, both signs, a range of lies.
    for lie in [-3000, -1550, -400, 400, 1550, 3000] {
        for pos in 0..3 {
            let mut s = vec![sample(1, 0), sample(2, 30)];
            s.insert(pos, liar(9, lie));
            let v = select(&s, &rules()).unwrap();
            assert!(v.offset.as_nanos().abs() < 40_000_000, "{lie} {pos}");
        }
    }
}

#[test]
fn one_of_five_answering_cannot_step() {
    let r = rules();
    let v = select(&[sample(1, 999_000)], &r).unwrap();
    assert!(matches!(
        kaintp::decide(&v, 5, now(), &r),
        kaintp::Action::NeedsPerson(_)
    ));
    // Nor a small step; a slew is still fine, a lone configured server steps.
    let v = select(&[sample(1, 5_000)], &r).unwrap();
    assert!(matches!(
        kaintp::decide(&v, 5, now(), &r),
        kaintp::Action::NeedsPerson(_)
    ));
    assert!(matches!(
        kaintp::decide(&v, 1, now(), &r),
        kaintp::Action::Step(_)
    ));
    let v = select(&[sample(1, 50)], &r).unwrap();
    assert!(matches!(
        kaintp::decide(&v, 5, now(), &r),
        kaintp::Action::Slew(_)
    ));
}

#[test]
fn the_era_follows_the_floor_when_the_clock_is_wrong() {
    // Local clock at 1970 (it lost its time), the floor in mid-2036, a server
    // just past the 2036 wrap: read in the right era.
    let wrap = (1i64 << 32) - 2_208_988_800;
    let r = Rules::new(Time::unix(wrap - 1_000_000));
    let srv = wrap + 100;
    let mut q = Query::new(1, nonce(1), Time::unix(0)).unwrap();
    let b = Srv::honest(nonce(1), Time::unix(srv), Time::unix(srv)).bytes();
    let s = q.reply(&b, Time::unix(0), &r).unwrap();
    assert_eq!(s.server_time, Time::unix(srv));
    // The clock at 0 and the server in 2041: past 68 years, so a named
    // overflow rather than a wrong era.
    let r = Rules::new(Time::unix(2_300_000_000));
    let mut q = Query::new(1, nonce(1), Time::unix(0)).unwrap();
    let b = Srv::honest(
        nonce(1),
        Time::unix(2_300_000_100),
        Time::unix(2_300_000_100),
    )
    .bytes();
    assert_eq!(q.reply(&b, Time::unix(0), &r), Err(Error::Overflow));
    // 70 years ahead of a good clock, with a floor that says so: overflow.
    let far = T0 + 70 * 365 * 86_400;
    let r = Rules::new(Time::unix(far - 10));
    let mut q = Query::new(1, nonce(1), now()).unwrap();
    let b = Srv::honest(nonce(1), Time::unix(far), Time::unix(far)).bytes();
    assert_eq!(q.reply(&b, now(), &r), Err(Error::Overflow));
}

#[test]
fn a_reply_after_max_delay_is_too_slow() {
    let mut q = Query::new(1, nonce(1), now()).unwrap();
    let b = Srv::honest(nonce(1), t(T0, 10), t(T0, 11)).bytes();
    assert_eq!(q.reply(&b, t(T0 + 5, 1), &rules()), Err(Error::TooSlow));
    // It was the answer: a second try is a replay.
    assert_eq!(q.reply(&b, t(T0, 20), &rules()), Err(Error::Replayed));
    // Exactly at the bound is read.
    let mut q = Query::new(1, nonce(1), now()).unwrap();
    assert!(q.reply(&b, t(T0 + 5, 0), &rules()).is_ok());
}

#[test]
fn span_from_nanos_does_not_wrap() {
    assert!(Span::from_nanos(1_000_000_000).is_some());
    assert_eq!(Span::from_nanos(1_000_000_000).unwrap(), Span::from_secs(1));
    assert!(Span::from_nanos(i64::MAX).is_none());
    assert!(Span::from_nanos(i64::MIN).is_none());
    assert!(Span::from_nanos(2_000_000_000 * 1_000_000_000).is_some());
    assert!(Span::from_nanos(3_000_000_000 * 1_000_000_000).is_none());
}
