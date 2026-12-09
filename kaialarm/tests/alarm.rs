//! Alarms across the changes of a zone, built from POSIX TZ strings (no tz
//! data is read).

use kaialarm::{Alarm, AlarmClock, Days, Error, MAX_SNOOZE_MINUTES, next_fire, snooze};
use tzcore::{DateTime, Zone};

fn utc(y: i32, mo: u8, d: u8, h: u8, mi: u8) -> i64 {
    DateTime::date(y, mo, d).at(h, mi, 0).seconds()
}

fn ny() -> Zone {
    Zone::from_rule("EST5EDT,M3.2.0,M11.1.0").unwrap()
}

fn alarm(h: u8, m: u8, days: Days) -> Alarm {
    Alarm::new(h, m, days).unwrap()
}

#[test]
fn a_time_in_the_spring_forward_gap_fires_at_the_first_instant_after_it() {
    // 2024-03-10: 02:00 EST jumps to 03:00 EDT, at 07:00 UTC.
    let z = ny();
    let jump = utc(2024, 3, 10, 7, 0);
    let a = alarm(2, 30, Days::EVERY_DAY);
    assert_eq!(next_fire(&a, &z, utc(2024, 3, 9, 12, 0)), Some(jump));
    // The first minute of the gap, and the first minute after it, are the
    // same instant; the day after is an ordinary 02:30 EDT.
    assert_eq!(
        next_fire(&alarm(2, 0, Days::EVERY_DAY), &z, jump - 3600),
        Some(jump)
    );
    assert_eq!(
        next_fire(&alarm(3, 0, Days::EVERY_DAY), &z, jump - 3600),
        Some(jump)
    );
    assert_eq!(next_fire(&a, &z, jump), Some(utc(2024, 3, 11, 6, 30)));
    // The minute before the gap is untouched.
    assert_eq!(
        next_fire(&alarm(1, 59, Days::EVERY_DAY), &z, utc(2024, 3, 9, 12, 0)),
        Some(utc(2024, 3, 10, 6, 59))
    );
}

#[test]
fn a_time_in_the_repeated_hour_fires_once() {
    // 2024-11-03: 02:00 EDT falls back to 01:00 EST, at 06:00 UTC. 01:30
    // comes at 05:30 UTC (EDT) and again at 06:30 UTC (EST).
    let z = ny();
    let a = alarm(1, 30, Days::EVERY_DAY);
    let first = utc(2024, 11, 3, 5, 30);
    assert_eq!(next_fire(&a, &z, utc(2024, 11, 2, 12, 0)), Some(first));
    assert_eq!(next_fire(&a, &z, first), Some(utc(2024, 11, 4, 6, 30)));
    assert_eq!(
        next_fire(&a, &z, utc(2024, 11, 3, 6, 15)),
        Some(utc(2024, 11, 4, 6, 30))
    );
    // A watch across the whole night rings once.
    let mut w = AlarmClock::new(a, utc(2024, 11, 3, 4, 0));
    let mut rings = 0;
    let mut t = utc(2024, 11, 3, 4, 0);
    while t < utc(2024, 11, 3, 9, 0) {
        t += 60;
        if let Some(at) = w.poll(&z, t) {
            assert_eq!(at, first);
            rings += 1;
        }
    }
    assert_eq!(rings, 1);
}

#[test]
fn a_transition_on_the_alarms_minute() {
    let z = ny();
    // The fall back is at 02:00 EDT: 02:00 is the second hour's first
    // minute, the repeated one comes twice only through 01:59.
    assert_eq!(
        next_fire(&alarm(2, 0, Days::EVERY_DAY), &z, utc(2024, 11, 3, 0, 0)),
        Some(utc(2024, 11, 3, 7, 0)),
        "02:00 EST, once, after the hour repeats"
    );
    assert_eq!(
        next_fire(&alarm(1, 0, Days::EVERY_DAY), &z, utc(2024, 11, 3, 0, 0)),
        Some(utc(2024, 11, 3, 5, 0)),
        "01:00 EDT, the first"
    );
}

#[test]
fn the_southern_hemisphere_and_an_odd_offset() {
    // Sydney: 2024-10-06 02:00 AEST (+10) jumps to 03:00 AEDT, 16:00 UTC the
    // evening before.
    let sydney = Zone::from_rule("AEST-10AEDT,M10.1.0,M4.1.0/3").unwrap();
    assert_eq!(
        next_fire(
            &alarm(2, 30, Days::EVERY_DAY),
            &sydney,
            utc(2024, 10, 5, 12, 0)
        ),
        Some(utc(2024, 10, 5, 16, 0))
    );
    // Kathmandu, +5:45 and no change.
    let ktm = Zone::from_rule("NPT-5:45").unwrap();
    assert_eq!(
        next_fire(&alarm(6, 0, Days::EVERY_DAY), &ktm, utc(2024, 1, 1, 0, 0)),
        Some(utc(2024, 1, 1, 0, 15))
    );
}

#[test]
fn a_zone_with_no_transitions() {
    let z = Zone::from_rule("UTC0").unwrap();
    let a = alarm(23, 59, Days::EVERY_DAY);
    assert_eq!(
        next_fire(&a, &z, utc(2024, 2, 28, 23, 59)),
        Some(utc(2024, 2, 29, 23, 59))
    );
    assert_eq!(
        next_fire(&a, &z, utc(2024, 2, 29, 23, 59)),
        Some(utc(2024, 3, 1, 23, 59))
    );
    assert_eq!(
        next_fire(&alarm(0, 0, Days::EVERY_DAY), &z, 0),
        Some(86_400)
    );
    assert_eq!(next_fire(&alarm(0, 0, Days::EVERY_DAY), &z, -1), Some(0));
}

#[test]
fn weekday_sets_and_the_empty_set() {
    let z = Zone::from_rule("UTC0").unwrap();
    // 2024-03-08 was a Friday.
    let fri_evening = utc(2024, 3, 8, 20, 0);
    let weekdays = alarm(8, 0, Days::WEEKDAYS);
    assert_eq!(
        next_fire(&weekdays, &z, fri_evening),
        Some(utc(2024, 3, 11, 8, 0))
    );
    let weekend = alarm(8, 0, Days::WEEKEND);
    assert_eq!(
        next_fire(&weekend, &z, fri_evening),
        Some(utc(2024, 3, 9, 8, 0))
    );
    let sunday_only = alarm(8, 0, Days::from_bits(1).unwrap());
    assert_eq!(
        next_fire(&sunday_only, &z, fri_evening),
        Some(utc(2024, 3, 10, 8, 0))
    );
    assert_eq!(
        next_fire(&sunday_only, &z, utc(2024, 3, 10, 8, 0)),
        Some(utc(2024, 3, 17, 8, 0))
    );
    // The empty set is a one-shot: the next time 08:00 comes, any day.
    let once = alarm(8, 0, Days::NONE);
    assert_eq!(
        next_fire(&once, &z, fri_evening),
        Some(utc(2024, 3, 9, 8, 0))
    );
    assert_eq!(
        next_fire(&once, &z, utc(2024, 3, 9, 7, 59)),
        Some(utc(2024, 3, 9, 8, 0))
    );
    // A weekday that falls in a gap keeps its own date: Sunday 2024-03-10.
    let ny = ny();
    assert_eq!(
        next_fire(
            &alarm(2, 30, Days::from_bits(1).unwrap()),
            &ny,
            utc(2024, 3, 8, 0, 0)
        ),
        Some(utc(2024, 3, 10, 7, 0))
    );
}

#[test]
fn a_bad_alarm_is_refused() {
    assert_eq!(Alarm::new(24, 0, Days::NONE), Err(Error::BadTime));
    assert_eq!(Alarm::new(23, 60, Days::NONE), Err(Error::BadTime));
    assert_eq!(Alarm::new(255, 255, Days::NONE), Err(Error::BadTime));
    assert!(Alarm::new(23, 59, Days::NONE).is_ok());
    assert!(Alarm::new(0, 0, Days::NONE).is_ok());
    assert_eq!(Days::from_bits(0x80), Err(Error::BadDays));
    assert_eq!(Days::from_bits(0xff), Err(Error::BadDays));
    assert_eq!(Days::from_bits(0x7f), Ok(Days::EVERY_DAY));
    assert!(!Days::EVERY_DAY.contains(7));
    assert!(!Days::EVERY_DAY.contains(255));
}

#[test]
fn every_minute_of_the_day_keeps_a_day_apart_through_both_changes() {
    // Every alarm time, 1440 of them, chained over the spring and the fall
    // changes: each fire comes after the last, and the gap between two is a
    // day give or take the hour the clocks moved (never 0, never a skipped
    // day).
    let z = ny();
    for start in [utc(2024, 3, 7, 0, 0), utc(2024, 10, 31, 0, 0)] {
        for h in 0..24 {
            for m in 0..60 {
                let a = alarm(h, m, Days::EVERY_DAY);
                let mut t = start;
                for _ in 0..8 {
                    let n = next_fire(&a, &z, t).unwrap();
                    assert!(n > t);
                    let step = n - t;
                    if t != start {
                        assert!(
                            (23 * 3600..=25 * 3600).contains(&step),
                            "{h}:{m} step {step}"
                        );
                    }
                    t = n;
                }
            }
        }
    }
}

#[test]
fn a_moment_far_out_is_none_and_never_a_panic() {
    let z = ny();
    let a = alarm(12, 0, Days::EVERY_DAY);
    for after in [
        i64::MIN,
        i64::MIN + 1,
        i64::MAX,
        i64::MAX - 1,
        1 << 41,
        -(1 << 41),
    ] {
        assert_eq!(next_fire(&a, &z, after), None, "{after}");
    }
    assert!(next_fire(&a, &z, 1 << 40).is_some());
    assert!(next_fire(&a, &z, -(1 << 40)).is_some());
}

#[test]
fn a_clock_that_steps_back_never_rings_twice() {
    let z = Zone::from_rule("UTC0").unwrap();
    let mut w = AlarmClock::new(alarm(8, 0, Days::EVERY_DAY), utc(2024, 3, 8, 7, 0));
    assert_eq!(w.poll(&z, utc(2024, 3, 8, 7, 59)), None);
    assert_eq!(
        w.poll(&z, utc(2024, 3, 8, 8, 1)),
        Some(utc(2024, 3, 8, 8, 0))
    );
    // It steps back an hour and walks over 08:00 again: nothing.
    assert_eq!(w.poll(&z, utc(2024, 3, 8, 7, 0)), None);
    assert_eq!(w.seen(), utc(2024, 3, 8, 8, 1));
    assert_eq!(w.poll(&z, utc(2024, 3, 8, 8, 0)), None);
    assert_eq!(w.poll(&z, utc(2024, 3, 8, 8, 1)), None);
    assert_eq!(w.poll(&z, utc(2024, 3, 8, 9, 0)), None);
    assert_eq!(
        w.poll(&z, utc(2024, 3, 9, 8, 0)),
        Some(utc(2024, 3, 9, 8, 0))
    );
}

#[test]
fn a_clock_that_jumps_ahead_rings_once() {
    let z = Zone::from_rule("UTC0").unwrap();
    let mut w = AlarmClock::new(alarm(8, 0, Days::EVERY_DAY), utc(2024, 3, 8, 9, 0));
    assert_eq!(
        w.poll(&z, utc(2024, 3, 18, 9, 0)),
        Some(utc(2024, 3, 9, 8, 0))
    );
    assert_eq!(w.poll(&z, utc(2024, 3, 18, 9, 1)), None);
    assert_eq!(
        w.poll(&z, utc(2024, 3, 19, 8, 0)),
        Some(utc(2024, 3, 19, 8, 0))
    );
    // A watch at either end of the clock.
    let mut w = AlarmClock::new(alarm(8, 0, Days::EVERY_DAY), i64::MAX - 5);
    assert_eq!(w.poll(&z, i64::MAX), None);
    let mut w = AlarmClock::new(alarm(8, 0, Days::EVERY_DAY), i64::MIN);
    assert_eq!(w.poll(&z, i64::MAX), None);
    assert_eq!(w.poll(&z, 0), None);
}

#[test]
fn a_one_shot_alarm_started_on_its_minute_waits_a_day() {
    let z = Zone::from_rule("UTC0").unwrap();
    let mut w = AlarmClock::new(alarm(8, 0, Days::NONE), utc(2024, 3, 8, 8, 0));
    assert_eq!(w.poll(&z, utc(2024, 3, 8, 8, 30)), None);
    assert_eq!(
        w.poll(&z, utc(2024, 3, 9, 8, 0)),
        Some(utc(2024, 3, 9, 8, 0))
    );
}

#[test]
fn snooze_is_capped() {
    let now = utc(2024, 3, 8, 8, 0);
    assert_eq!(snooze(now, 9, 0, 3), Ok(now + 540));
    assert_eq!(snooze(now, 9, 2, 3), Ok(now + 540));
    assert_eq!(snooze(now, 9, 3, 3), Err(Error::TooManySnoozes));
    assert_eq!(snooze(now, 9, 0, 0), Err(Error::TooManySnoozes));
    assert_eq!(snooze(now, 9, 255, 255), Err(Error::TooManySnoozes));
    assert_eq!(snooze(now, 0, 0, 3), Err(Error::BadSnooze));
    assert_eq!(
        snooze(now, MAX_SNOOZE_MINUTES + 1, 0, 3),
        Err(Error::BadSnooze)
    );
    assert_eq!(snooze(now, u32::MAX, 0, 3), Err(Error::BadSnooze));
    assert_eq!(snooze(now, MAX_SNOOZE_MINUTES, 0, 3), Ok(now + 86_400));
    assert_eq!(snooze(i64::MAX, 1, 0, 3), Err(Error::OutOfRange));
    assert_eq!(snooze(i64::MAX - 60, 1, 0, 3), Ok(i64::MAX));
}

#[test]
fn a_one_shot_rings_once_and_not_again_the_next_day() {
    let z = Zone::from_rule("UTC0").unwrap();
    let mut w = AlarmClock::new(alarm(8, 0, Days::NONE), utc(2024, 3, 8, 7, 0));
    assert!(!w.is_spent());
    assert_eq!(
        w.poll(&z, utc(2024, 3, 8, 8, 1)),
        Some(utc(2024, 3, 8, 8, 0))
    );
    assert!(w.is_spent());
    for d in 9..=20 {
        assert_eq!(w.poll(&z, utc(2024, 3, d, 8, 1)), None, "day {d}");
    }
    // A repeating alarm is never spent.
    let mut r = AlarmClock::new(alarm(8, 0, Days::EVERY_DAY), utc(2024, 3, 8, 7, 0));
    assert!(r.poll(&z, utc(2024, 3, 8, 8, 1)).is_some() && !r.is_spent());
    assert!(r.poll(&z, utc(2024, 3, 9, 8, 1)).is_some());
}

#[test]
fn a_snooze_keeps_a_spent_one_shot_ringing_until_it_is_used_up() {
    let z = Zone::from_rule("UTC0").unwrap();
    let ring = utc(2024, 3, 8, 8, 0);
    let mut w = AlarmClock::new(alarm(8, 0, Days::NONE), ring - 60);
    assert_eq!(w.poll(&z, ring + 1), Some(ring));
    assert_eq!(w.snooze(ring + 1, 9, 2), Ok(ring + 1 + 540));
    assert_eq!(w.snoozed_until(), Some(ring + 541));
    assert_eq!(w.poll(&z, ring + 540), None);
    assert_eq!(w.poll(&z, ring + 541), Some(ring + 541));
    assert_eq!(w.snoozed_until(), None);
    assert_eq!(w.snooze(ring + 541, 9, 2), Ok(ring + 541 + 540));
    assert_eq!(w.snooze(ring + 542, 9, 2), Err(Error::TooManySnoozes));
    assert_eq!(w.poll(&z, ring + 1_081), Some(ring + 1_081));
    // Spent: nothing after, a day on included.
    assert_eq!(w.poll(&z, ring + 86_400 * 3), None);
    assert!(w.is_spent());
    // A snooze after a repeating alarm's ring, and the alarm ringing by
    // itself again gives the snoozes back.
    let mut r = AlarmClock::new(alarm(8, 0, Days::EVERY_DAY), ring - 60);
    assert_eq!(r.poll(&z, ring + 1), Some(ring));
    assert!(r.snooze(ring + 1, 9, 1).is_ok());
    assert_eq!(r.snooze(ring + 2, 9, 1), Err(Error::TooManySnoozes));
    assert_eq!(r.poll(&z, ring + 600), Some(ring + 541));
    assert_eq!(r.poll(&z, ring + 86_401), Some(ring + 86_400));
    assert!(r.snooze(ring + 86_401, 9, 1).is_ok());
}

#[test]
fn a_bogus_future_now_is_undone_by_resync() {
    let z = Zone::from_rule("UTC0").unwrap();
    let mut w = AlarmClock::new(alarm(8, 0, Days::EVERY_DAY), utc(2024, 3, 8, 7, 0));
    // The clock read the year 2030 before it was set, then was corrected.
    assert_eq!(
        w.poll(&z, utc(2030, 1, 1, 0, 0)),
        Some(utc(2024, 3, 8, 8, 0))
    );
    assert_eq!(w.poll(&z, utc(2024, 3, 9, 8, 1)), None, "dead until 2030");
    w.resync(utc(2024, 3, 9, 7, 0));
    assert_eq!(w.seen(), utc(2024, 3, 9, 7, 0));
    assert_eq!(
        w.poll(&z, utc(2024, 3, 9, 8, 1)),
        Some(utc(2024, 3, 9, 8, 0))
    );
}
