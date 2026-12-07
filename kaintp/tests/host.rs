//! Whole scenarios: several servers, the filter, and the decision.
mod common;
use common::*;
use kaintp::{Action, Error, Kod, Query, Sample, SelectError, Span, Time, decide, select};

fn now() -> Time {
    Time::unix(T0)
}

fn set(thetas: &[i64]) -> Vec<Sample> {
    thetas
        .iter()
        .enumerate()
        .map(|(i, &th)| sample(i as u32, th))
        .collect()
}

fn near(s: Span, want_ms: i64) {
    let d = (s.as_nanos() - i128::from(want_ms) * 1_000_000).abs();
    assert!(d < 100_000, "{} ns vs {want_ms} ms", s.as_nanos());
}

#[test]
fn honest_servers_agree_and_a_small_offset_slews() {
    let v = select(&set(&[40, 45, 50, 38, 52]), &rules()).unwrap();
    assert_eq!((v.agree, v.total), (5, 5));
    near(v.offset, 45);
    assert_eq!(decide(&v, 5, now(), &rules()), Action::Slew(v.offset));
}

#[test]
fn a_larger_offset_steps() {
    let v = select(&set(&[2000, 2003, 1998]), &rules()).unwrap();
    assert_eq!(decide(&v, 3, now(), &rules()), Action::Step(v.offset));
}

#[test]
fn one_server_lying_by_an_hour_does_not_move_the_clock() {
    let h = 3_600_000;
    for liar in [h, -h] {
        for pos in 0..3 {
            let mut th = vec![10, 12, 9];
            th[pos] = liar;
            let v = select(&set(&th), &rules()).unwrap();
            assert_eq!((v.agree, v.total), (2, 3));
            assert!(v.offset.as_nanos().abs() < 20_000_000);
            assert!(matches!(decide(&v, 3, now(), &rules()), Action::Slew(_)));
        }
    }
}

#[test]
fn two_of_five_lying_the_result_holds() {
    let h = 3_600_000;
    for th in [
        [h, 10, 11, 12, -h],
        [h, h + 5, 10, 11, 12],
        [-h, 10, h, 12, 9],
    ] {
        let v = select(&set(&th), &rules()).unwrap();
        assert_eq!((v.agree, v.total), (3, 5));
        assert!(v.offset.as_nanos().abs() < 20_000_000, "{th:?}");
        assert!(matches!(decide(&v, 5, now(), &rules()), Action::Slew(_)));
    }
}

#[test]
fn a_liar_inside_a_wide_interval_cannot_pull_past_the_honest_ones() {
    // The liar's offset is 90 ms; with a long path its interval still holds
    // the honest ones. The median of those that agree stays with the honest.
    let mut s = set(&[0, 2, -2, 1]);
    s.push(sample(9, 90));
    let v = select(&s, &rules()).unwrap();
    assert!(
        v.offset.as_nanos().abs() < 5_000_000,
        "{}",
        v.offset.as_nanos()
    );
}

#[test]
fn all_servers_disagreeing_gives_no_step() {
    let r = select(&set(&[0, 60_000, 120_000, 180_000, 240_000]), &rules());
    assert_eq!(r, Err(SelectError::NoMajority));
    assert_eq!(
        select(&set(&[0, 60_000]), &rules()),
        Err(SelectError::NoMajority)
    );
    // Two against two.
    assert_eq!(
        select(&set(&[0, 5, 60_000, 60_005]), &rules()),
        Err(SelectError::NoMajority)
    );
}

#[test]
fn one_server_voting_many_times_counts_once() {
    let mut s = set(&[10, 12]);
    for _ in 0..50 {
        s.push(sample(7, 3_600_000));
    }
    // Three servers: the liar is one of three.
    let v = select(&s, &rules()).unwrap();
    assert_eq!((v.agree, v.total), (2, 3));
    assert!(v.offset.as_nanos().abs() < 20_000_000);
    // The server's best sample is the one kept.
    let a = sample(3, 100);
    let mut b = a;
    b.delay = Span::from_secs(2);
    b.offset = Span::from_secs(9);
    let v = select(&[b, a], &rules()).unwrap();
    assert_eq!(v.offset, a.offset);
}

#[test]
fn a_large_step_needs_a_majority_of_the_configured_servers() {
    let hour = 3_600_000;
    let r = rules();
    // One of one: not enough (quorum 2).
    let v = select(&set(&[hour]), &r).unwrap();
    assert!(matches!(decide(&v, 1, now(), &r), Action::NeedsPerson(_)));
    // Three of three agree.
    let v = select(&set(&[hour, hour + 3, hour - 2]), &r).unwrap();
    assert!(matches!(decide(&v, 3, now(), &r), Action::Step(_)));
    // Two heard of five configured: not a majority of the five.
    let v = select(&set(&[hour, hour + 3]), &r).unwrap();
    assert_eq!(v.agree, 2);
    assert!(matches!(decide(&v, 5, now(), &r), Action::NeedsPerson(_)));
    // Three of five.
    let v = select(&set(&[hour, hour + 3, hour - 2]), &r).unwrap();
    assert!(matches!(decide(&v, 5, now(), &r), Action::Step(_)));
}

#[test]
fn the_step_cap_is_inclusive() {
    let r = rules();
    let at = select(&set(&[1_000_000]), &r).unwrap();
    assert!(matches!(decide(&at, 1, now(), &r), Action::Step(_)));
    let over = select(&set(&[1_000_100]), &r).unwrap();
    assert!(matches!(
        decide(&over, 1, now(), &r),
        Action::NeedsPerson(_)
    ));
}

#[test]
fn never_back_past_the_floor() {
    let mut r = rules();
    // A floor 3 s before now: a step back of 5 s passes it, 1 s does not.
    r.floor = Time::unix(T0 - 3);
    let (mut q, b, got) = exchange(1, now(), -5000, 40, |_| {});
    assert_eq!(q.reply(&b, got, &r), Err(Error::BeforeFloor));
    // Server times at the floor are fine, but a decision from a verdict that
    // would go back past it is refused too.
    let v = select(&set(&[-1000, -1001]), &rules()).unwrap();
    let mut r = rules();
    r.floor = Time::unix(T0 + 100);
    assert_eq!(decide(&v, 2, now(), &r), Action::BelowFloor);
    // Forward is always fine.
    let v = select(&set(&[1000, 1001]), &rules()).unwrap();
    assert!(matches!(decide(&v, 2, now(), &r), Action::Step(_)));
}

#[test]
fn kiss_o_death_codes_stop_queries() {
    for (code, stops) in [
        (b"RATE", true),
        (b"DENY", true),
        (b"RSTR", true),
        (b"INIT", false),
        (b"STEP", false),
    ] {
        let (mut q, b, got) = exchange(1, now(), 0, 40, |s| {
            s.stratum = 0;
            s.refid = *code;
            s.li = 3;
            s.rx = 0;
            s.tx = 0;
        });
        match q.reply(&b, got, &rules()) {
            Err(Error::Kod(k)) => {
                assert_eq!(k.stops_queries(), stops);
                if !stops {
                    assert_eq!(k, Kod::Other(*code));
                }
            }
            x => panic!("{x:?}"),
        }
    }
}

#[test]
fn a_spoof_does_not_end_the_query_and_the_real_reply_is_read_once() {
    let (mut q, good, got) = exchange(1, now(), 25, 40, |_| {});
    let (_, spoof, _) = exchange(1, now(), 3_600_000, 40, |s| s.origin ^= 1);
    assert_eq!(q.reply(&spoof, got, &rules()), Err(Error::OriginMismatch));
    let s = q.reply(&good, got, &rules()).unwrap();
    near(s.offset, 25);
    assert_eq!(q.reply(&good, got, &rules()), Err(Error::Replayed));
    // A replay to a new query (new nonce) of the old reply is a mismatch.
    let mut q2 = Query::new(1, nonce(1) ^ 0xFF, now()).unwrap();
    assert_eq!(q2.reply(&good, got, &rules()), Err(Error::OriginMismatch));
}

#[test]
fn version_3_servers_are_read() {
    let (mut q, b, got) = exchange(1, now(), 25, 40, |s| s.vn = 3);
    near(q.reply(&b, got, &rules()).unwrap().offset, 25);
}

#[test]
fn leap_warnings_are_carried() {
    for (li, want) in [
        (0, kaintp::Leap::None),
        (1, kaintp::Leap::Insert),
        (2, kaintp::Leap::Delete),
    ] {
        let (mut q, b, got) = exchange(1, now(), 0, 40, |s| s.li = li);
        assert_eq!(q.reply(&b, got, &rules()).unwrap().leap, want);
    }
}

#[test]
fn a_poll_cycle_end_to_end() {
    // Five servers, one dead, one lying: the sample set decides.
    let r = rules();
    let mut samples = Vec::new();
    let mut dead = 0;
    for i in 0..5u32 {
        let (mut q, b, got) = exchange(
            i,
            now(),
            [300, 310, 3_600_000, 305, 0][i as usize],
            60,
            |_| {},
        );
        if i == 4 {
            dead += 1;
            continue; // no reply
        }
        samples.push(q.reply(&b, got, &r).unwrap());
    }
    assert_eq!(dead, 1);
    let v = select(&samples, &r).unwrap();
    assert_eq!((v.agree, v.total), (3, 4));
    assert_eq!(decide(&v, 5, now(), &r), Action::Step(v.offset));
    near(v.offset, 305);
}
