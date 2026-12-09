//! Timers and the stopwatch.

use kaialarm::{Error, MAX_LAPS, MAX_TIMER_MS, Stopwatch, Timer};

#[test]
fn a_timer_counts_down_pauses_and_resumes() {
    let mut t = Timer::start(10_000, 1_000).unwrap();
    assert!(t.running() && !t.done(1_000));
    assert_eq!(t.remaining(1_000), 10_000);
    assert_eq!(t.remaining(4_000), 7_000);
    assert_eq!(t.ends_at(), Some(11_000));
    t.pause(4_000);
    assert!(!t.running());
    assert_eq!(t.remaining(900_000), 7_000);
    assert_eq!(t.ends_at(), None);
    t.pause(5_000);
    assert_eq!(
        t.remaining(5_000),
        7_000,
        "pausing twice holds the same time"
    );
    t.resume(100_000);
    assert_eq!(t.ends_at(), Some(107_000));
    t.resume(101_000);
    assert_eq!(
        t.ends_at(),
        Some(107_000),
        "resuming a running timer changes nothing"
    );
    assert_eq!(t.remaining(106_999), 1);
    assert!(!t.done(106_999));
    assert!(t.done(107_000));
    assert!(t.done(i64::MAX));
    t.pause(200_000);
    t.resume(300_000);
    assert!(!t.running(), "a finished timer does not run again");
    t.reset();
    assert_eq!(t.remaining(0), 10_000);
    assert!(!t.running());
}

#[test]
fn a_timer_of_nothing_or_of_forever_is_refused() {
    assert_eq!(Timer::start(0, 0), Err(Error::ZeroTimer));
    assert_eq!(Timer::start(u64::MAX, 0), Err(Error::TimerTooLong));
    assert_eq!(Timer::start(MAX_TIMER_MS + 1, 0), Err(Error::TimerTooLong));
    assert!(Timer::start(MAX_TIMER_MS, 0).is_ok());
    assert!(Timer::start(1, 0).is_ok());
    // The longest, started at the end of the clock: no overflow.
    let t = Timer::start(MAX_TIMER_MS, i64::MAX).unwrap();
    assert_eq!(t.ends_at(), None);
    assert_eq!(t.remaining(i64::MAX), MAX_TIMER_MS);
    assert_eq!(t.remaining(i64::MIN), MAX_TIMER_MS);
}

#[test]
fn a_clock_that_steps_back_does_not_extend_a_timer_or_panic() {
    let mut t = Timer::start(10_000, 5_000).unwrap();
    assert_eq!(t.remaining(2_000), 10_000);
    t.pause(2_000);
    assert_eq!(t.remaining(2_000), 10_000);
    t.resume(2_000);
    assert_eq!(t.remaining(3_000), 9_000);
    let far = Timer::start(10_000, i64::MIN).unwrap();
    assert!(far.done(i64::MAX));
}

#[test]
fn the_stopwatch_runs_stops_and_laps() {
    let mut s = Stopwatch::new();
    assert_eq!(s.elapsed(500), 0);
    s.start(1_000);
    s.start(9_000);
    assert_eq!(s.elapsed(3_500), 2_500);
    let l1 = s.lap(3_500).unwrap();
    assert_eq!((l1.number, l1.split, l1.total), (1, 2_500, 2_500));
    let l2 = s.lap(4_000).unwrap();
    assert_eq!((l2.number, l2.split, l2.total), (2, 500, 3_000));
    s.stop(5_000);
    assert_eq!(s.elapsed(99_999), 4_000);
    let l3 = s.lap(99_999).unwrap();
    assert_eq!(
        (l3.split, l3.total),
        (1_000, 4_000),
        "a stopped watch laps at its time"
    );
    s.start(10_000);
    assert_eq!(s.elapsed(10_500), 4_500);
    assert_eq!(s.laps().len(), 3);
    assert_eq!(s.best_and_worst(), Some((2, 1)));
    s.reset();
    assert!(s.laps().is_empty() && !s.running() && s.elapsed(0) == 0);
    assert_eq!(s.best_and_worst(), None);
}

#[test]
fn ties_for_best_and_worst_go_to_the_first_lap() {
    let mut s = Stopwatch::new();
    s.start(0);
    for t in [100, 200, 300] {
        s.lap(t).unwrap();
    }
    assert_eq!(s.best_and_worst(), Some((1, 1)));
}

#[test]
fn ten_thousand_laps_stop_at_the_cap() {
    let mut s = Stopwatch::new();
    s.start(0);
    let mut kept = 0;
    let mut refused = 0;
    for i in 0..10_000_i64 {
        match s.lap(i * 10) {
            Ok(l) => {
                kept += 1;
                assert_eq!(l.number as usize, kept);
            }
            Err(e) => {
                assert_eq!(e, Error::TooManyLaps);
                refused += 1;
            }
        }
    }
    assert_eq!((kept, refused), (MAX_LAPS, 10_000 - MAX_LAPS));
    assert_eq!(s.laps().len(), MAX_LAPS);
    assert_eq!(
        s.laps()[MAX_LAPS - 1].total,
        (MAX_LAPS as u64 - 1) * 10,
        "the first laps are the ones kept"
    );
    // Time still runs after the cap.
    assert_eq!(s.elapsed(100_000), 100_000);
}

#[test]
fn the_stopwatch_survives_a_clock_at_either_end_or_going_back() {
    let mut s = Stopwatch::new();
    s.start(i64::MIN);
    assert_eq!(s.elapsed(i64::MAX), u64::MAX);
    assert_eq!(s.elapsed(i64::MIN), 0);
    let l = s.lap(i64::MAX).unwrap();
    assert_eq!(l.total, u64::MAX);
    s.stop(i64::MAX);
    s.start(i64::MIN);
    assert_eq!(s.elapsed(i64::MAX), u64::MAX, "saturates, never wraps");
    let mut s = Stopwatch::new();
    s.start(1_000);
    assert_eq!(s.elapsed(500), 0, "a clock that went back is no time");
    s.stop(500);
    assert_eq!(s.elapsed(500), 0);
}

#[test]
fn a_step_back_a_tick_saw_loses_no_time_and_pause_keeps_it() {
    let mut t = Timer::start(10_000, 1_000).unwrap();
    t.tick(5_000);
    // The clock steps back to 2,000: the 4 s that passed are kept.
    assert_eq!(t.remaining(2_000), 6_000);
    t.pause(2_000);
    assert_eq!(t.remaining(2_000), 6_000);
    t.resume(2_500);
    assert_eq!(t.remaining(3_500), 5_000);
    // Without a tick the step back is not seen, and the timer may run long
    // by what was stepped back (documented): at most the length, no panic.
    let mut u = Timer::start(10_000, 1_000).unwrap();
    u.pause(500);
    assert_eq!(u.remaining(0), 10_000);
}

#[test]
fn the_stopwatch_keeps_what_a_tick_a_stop_or_a_lap_saw() {
    let mut s = Stopwatch::new();
    s.start(1_000);
    s.tick(5_000);
    assert_eq!(s.elapsed(2_000), 4_000);
    s.stop(2_000);
    assert_eq!(s.elapsed(2_000), 4_000, "stop keeps the 4 s");
    s.start(2_000);
    let lap = s.lap(9_000).unwrap();
    assert_eq!(lap.total, 11_000);
    assert_eq!(s.elapsed(3_000), 11_000, "a lap saw 9,000");
}
