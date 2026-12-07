//! The request bytes, the four-timestamp arithmetic by hand, and the era.
mod common;
use common::*;
use kaintp::{NTP_UNIX_OFFSET, Query, Time};

#[test]
fn request_is_mode_3_version_4_with_the_nonce() {
    let q = Query::new(7, 0x0102_0304_0506_0708, Time::unix(T0)).unwrap();
    let p = q.packet();
    assert_eq!(p.len(), 48);
    assert_eq!(p[0], 0x23);
    assert!(p[1..40].iter().all(|&b| b == 0));
    assert_eq!(&p[40..], &[1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(q.source(), 7);
    assert_eq!(q.sent(), Time::unix(T0));
}

#[test]
fn zero_nonce_is_refused() {
    assert_eq!(
        Query::new(0, 0, Time::unix(T0)).unwrap_err(),
        kaintp::Error::BadNonce
    );
}

#[test]
fn offset_and_delay_by_hand() {
    // T1 = 100.000, T2 = 105.000, T3 = 105.100, T4 = 100.400:
    // delay = 0.400 - 0.100 = 0.300, offset = (5.000 + 4.700) / 2 = 4.850.
    let base = T0;
    let mut q = Query::new(1, nonce(1), Time::unix(base)).unwrap();
    let b = Srv::honest(nonce(1), t(base + 5, 0), t(base + 5, 100)).bytes();
    let s = q.reply(&b, t(base, 400), &rules()).unwrap();
    assert!((s.delay.as_nanos() - 300_000_000).abs() < 2);
    assert!((s.offset.as_nanos() - 4_850_000_000).abs() < 2);
    assert_eq!(s.stratum, 2);
    assert_eq!(s.server_time, t(base + 5, 100));
    // Root distance: 31 ms / 2 + 16 ms.
    assert!((s.root_distance.as_nanos() - 31_500_000).abs() < 1_000_000);
}

#[test]
fn clock_behind_and_ahead() {
    assert!((run(1, -2500).unwrap().offset.as_nanos() + 2_500_000_000).abs() < 1000);
    assert!((run(1, 2500).unwrap().offset.as_nanos() - 2_500_000_000).abs() < 1000);
    assert!(run(1, 0).unwrap().offset.as_nanos().abs() < 1000);
}

#[test]
fn ntp_timestamps_round_trip_and_wrap() {
    assert_eq!(Time::unix(0).to_ntp(), (NTP_UNIX_OFFSET as u64) << 32);
    // 2036-02-07 06:28:16 UTC is the start of era 1: seconds wrap to 0.
    let wrap = (1i64 << 32) - NTP_UNIX_OFFSET;
    assert_eq!(wrap, 2_085_978_496);
    assert_eq!(Time::unix(wrap).to_ntp() >> 32, 0);
    assert_eq!(Time::unix(wrap - 1).to_ntp() >> 32, 0xFFFF_FFFF);
    let x = Time::from_nanos(5, 500_000_000).unwrap();
    assert_eq!(x.frac(), 0x8000_0000);
    assert_eq!(x.nanos(), 500_000_000);
    assert!(Time::from_nanos(5, 1_000_000_000).is_none());
}

#[test]
fn replies_across_the_2036_wrap_read_correctly() {
    let wrap = (1i64 << 32) - NTP_UNIX_OFFSET;
    let r = kaintp::Rules::new(Time::unix(1_700_000_000));
    // Local clock 1 s before the wrap, server 1 s after: era 1 on the wire.
    for (local, theta_s) in [
        (wrap - 1, 2i64),
        (wrap + 3, -2),
        (wrap - 1, 0),
        (wrap + 100, 0),
        (wrap - 100, 50),
    ] {
        let mut q = Query::new(1, nonce(1), Time::unix(local)).unwrap();
        let rx = Time::unix(local + theta_s);
        let b = Srv::honest(nonce(1), rx, rx).bytes();
        let s = q.reply(&b, Time::unix(local), &r).unwrap();
        assert_eq!(
            s.offset.as_nanos(),
            i128::from(theta_s) * 1_000_000_000,
            "{local} {theta_s}"
        );
        assert_eq!(s.server_time, rx);
    }
}

#[test]
fn later_eras_read_correctly_too() {
    // 2100 and 2200: the wire seconds have wrapped once and twice more.
    let r = kaintp::Rules::new(Time::unix(1_700_000_000));
    for local in [4_102_444_800i64, 7_258_118_400, 9_000_000_000] {
        let mut q = Query::new(1, nonce(1), Time::unix(local)).unwrap();
        let rx = Time::unix(local + 3);
        let b = Srv::honest(nonce(1), rx, rx).bytes();
        let s = q.reply(&b, Time::unix(local), &r).unwrap();
        assert_eq!(s.offset.as_nanos(), 3_000_000_000);
    }
}
