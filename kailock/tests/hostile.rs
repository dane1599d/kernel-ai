use kailock::*;

struct Never(u64);
impl Verifier for Never {
    fn verify(&mut self, _: &[u8]) -> bool {
        self.0 += 1;
        false
    }
}

fn cfg(kind: Kind) -> Config {
    Config {
        kind,
        idle_ms: 60_000,
    }
}

fn locked_at_cap(now: u64) -> Lock {
    let mut l = Lock::new(cfg(Kind::Pin), None, now);
    l.lock(Why::WinL, now);
    l
}

/// A million tries: each waits the longest wait, the verifier is called only
/// when the wait is over, and the count saturates, never wraps.
#[test]
fn a_million_tries_wait_the_cap_each_time() {
    let mut l = locked_at_cap(0);
    let mut v = Never(0);
    let mut now = 0u64;
    let mut waited = 0u64;
    for _ in 0..1_000_000u32 {
        match l.attempt("0000", now, &mut v) {
            Ok(_) => {}
            Err(Refused::Wait { remaining_ms }) => {
                assert!(remaining_ms <= MAX_WAIT_MS);
                waited += remaining_ms;
                now += remaining_ms;
                // The try the wait let through.
                assert!(l.attempt("0000", now, &mut v).is_ok());
            }
            Err(e) => panic!("{e:?}"),
        }
    }
    assert!(v.0 >= 1_000_000 / 2, "{}", v.0);
    assert!(l.fails() >= 1_000_000);
    assert!(waited > 100_000 * MAX_WAIT_MS, "{waited}");
    // Saturation: a count at the top stays there.
    let saved = encode(Saved {
        locked: true,
        fails: u32::MAX,
    });
    let mut l = Lock::new(cfg(Kind::Pin), Some(&saved), 0);
    let t = l.begin("1234", MAX_WAIT_MS).unwrap();
    assert_eq!(l.fails(), u32::MAX);
    assert_eq!(
        l.finish(t, false, MAX_WAIT_MS),
        Ok(Outcome::Wrong {
            wait_ms: MAX_WAIT_MS
        })
    );
}

/// A clock that steps back during a wait does not lengthen it past the
/// schedule, and a step forward only ends it.
#[test]
fn the_clock_stepping_back_never_stretches_a_wait() {
    let mut l = Lock::new(cfg(Kind::Pin), None, 10_000_000);
    l.lock(Why::WinL, 10_000_000);
    let mut v = Never(0);
    for _ in 0..4 {
        l.attempt("0000", 10_000_000, &mut v).unwrap();
    }
    assert_eq!(l.remaining_wait(10_000_000), 5_000);
    // An hour back: the wait is at most 5 s from there.
    assert_eq!(l.remaining_wait(10_000_000 - 3_600_000), 5_000);
    assert_eq!(l.remaining_wait(10_000_000 - 3_600_000 + 2_000), 3_000);
    // Back to 0 and forward again.
    assert_eq!(l.remaining_wait(0), 5_000);
    assert_eq!(l.remaining_wait(u64::MAX), 0);
}

#[test]
fn idle_with_a_clock_that_steps_back_waits_from_there() {
    let mut l = Lock::new(cfg(Kind::Pin), None, 1_000_000);
    l.tick(0);
    assert_eq!(l.state(), State::Unlocked);
    l.tick(59_999);
    assert_eq!(l.state(), State::Unlocked);
    l.tick(60_000);
    assert_eq!(l.state(), State::Locked);
}

/// A saved state that is truncated, zeroed, flipped, of another version or
/// the wrong size stays locked at the longest wait: nothing is given back.
#[test]
fn a_bad_saved_state_stays_locked_with_the_longest_wait() {
    let good = encode(Saved {
        locked: true,
        fails: 5,
    });
    let mut bad: Vec<Vec<u8>> = vec![vec![], vec![0; SAVED_LEN], vec![0xFF; SAVED_LEN]];
    for cut in 0..SAVED_LEN {
        bad.push(good[..cut].to_vec());
    }
    let mut longer = good.clone();
    longer.push(0);
    bad.push(longer);
    for i in 0..SAVED_LEN {
        for bit in 0..8 {
            let mut f = good.clone();
            f[i] ^= 1 << bit;
            bad.push(f);
        }
    }
    for b in &bad {
        assert!(decode(b).is_none(), "{b:?}");
        let mut l = Lock::new(cfg(Kind::Pin), Some(b), 0);
        assert_eq!(l.state(), State::Locked, "{b:?}");
        assert_eq!(l.fails(), CAPPED_FAILS);
        assert_eq!(l.remaining_wait(0), MAX_WAIT_MS);
        assert_eq!(l.route(), Route::LockField);
        assert!(l.take_effects().contains(&Effect::ClearClipboard));
    }
}

#[test]
fn a_good_saved_state_comes_back_and_a_restart_does_not_give_tries_back() {
    let mut l = Lock::new(cfg(Kind::Pin), None, 0);
    l.lock(Why::WinL, 0);
    let mut v = Never(0);
    for _ in 0..6 {
        let _ = l.attempt("0000", 10_000_000, &mut v);
    }
    let bytes = l
        .take_effects()
        .into_iter()
        .filter_map(|e| match e {
            Effect::Persist(b) => Some(b),
            _ => None,
        })
        .next_back()
        .unwrap();
    let mut again = Lock::new(cfg(Kind::Pin), Some(&bytes), 5);
    assert_eq!((again.state(), again.fails()), (State::Locked, l.fails()));
    assert!(again.remaining_wait(5) > 0);
}

/// The count is saved before the check: a restart in the middle of a try
/// finds it counted.
#[test]
fn a_try_is_saved_before_it_is_checked() {
    let mut l = Lock::new(cfg(Kind::Pin), None, 0);
    l.lock(Why::WinL, 0);
    l.take_effects();
    l.begin("1234", 0).unwrap();
    let saved = l.take_effects().into_iter().find_map(|e| match e {
        Effect::Persist(b) => Some(b),
        _ => None,
    });
    assert_eq!(
        decode(&saved.unwrap()),
        Some(Saved {
            locked: true,
            fails: 1
        })
    );
}

#[test]
fn a_megabyte_passphrase_and_odd_pins_are_not_tries() {
    let mut l = Lock::new(cfg(Kind::Passphrase), None, 0);
    l.lock(Why::WinL, 0);
    let mut v = Never(0);
    let huge = "x".repeat(1 << 20);
    for _ in 0..100 {
        assert_eq!(l.attempt(&huge, 0, &mut v), Err(Refused::Malformed));
    }
    assert_eq!((v.0, l.fails()), (0, 0));
    let mut l = Lock::new(cfg(Kind::Pin), None, 0);
    l.lock(Why::WinL, 0);
    for pin in ["١٢٣٤", "１２３４", "12３4", "1234\0"] {
        assert_eq!(l.attempt(pin, 0, &mut v), Err(Refused::Malformed));
    }
    assert_eq!((v.0, l.fails()), (0, 0));
}

/// Win+L while locked, while idle ticks go by, or during a wait changes
/// nothing; no input path unlocks without the verifier's yes.
#[test]
fn only_a_yes_from_the_verifier_unlocks() {
    let mut l = Lock::new(cfg(Kind::Pin), None, 0);
    l.lock(Why::Resume, 0);
    l.take_effects();
    l.lock(Why::WinL, 1);
    l.tick(u64::MAX);
    l.activity(5);
    assert_eq!(l.state(), State::Locked);
    assert!(l.take_effects().is_empty());
    let t = l.begin("1234", 1).unwrap();
    assert_eq!(l.finish(t, false, 1), Ok(Outcome::Wrong { wait_ms: 0 }));
    assert_eq!(l.state(), State::Locked);
    assert_eq!(l.finish(t, true, 1), Err(Refused::Stale));
}
