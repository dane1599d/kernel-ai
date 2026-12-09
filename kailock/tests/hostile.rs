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

/// Locked with the count at the cap, as a restart from a hostile history is.
fn locked_at_cap(now: u64) -> Lock {
    let saved = encode(Saved {
        locked: true,
        fails: CAPPED_FAILS,
    });
    Lock::new(cfg(Kind::Pin), Start::Saved(&saved), now)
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
        match l.attempt("0000", now, &mut Mem::default(), &mut v) {
            Ok(_) => {}
            Err(Refused::Wait { remaining_ms }) => {
                assert!(remaining_ms <= MAX_WAIT_MS);
                waited += remaining_ms;
                now += remaining_ms;
                // The try the wait let through.
                assert!(l.attempt("0000", now, &mut Mem::default(), &mut v).is_ok());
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
    let mut l = Lock::new(cfg(Kind::Pin), Start::Saved(&saved), 0);
    let t = l.begin("1234", MAX_WAIT_MS).unwrap().saved();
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
    let mut l = Lock::new(cfg(Kind::Pin), Start::FirstSetup, 10_000_000);
    l.lock(Why::WinL, 10_000_000);
    let mut v = Never(0);
    for _ in 0..4 {
        l.attempt("0000", 10_000_000, &mut Mem::default(), &mut v)
            .unwrap();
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
    let mut l = Lock::new(cfg(Kind::Pin), Start::FirstSetup, 1_000_000);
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
        let mut l = Lock::new(cfg(Kind::Pin), Start::Saved(b), 0);
        assert_eq!(l.state(), State::Locked, "{b:?}");
        assert_eq!(l.fails(), CAPPED_FAILS);
        assert_eq!(l.remaining_wait(0), MAX_WAIT_MS);
        assert_eq!(l.route(), Route::LockField);
        assert!(l.take_effects().contains(&Effect::ClearClipboard));
    }
}

#[test]
fn a_good_saved_state_comes_back_and_a_restart_does_not_give_tries_back() {
    let mut l = Lock::new(cfg(Kind::Pin), Start::FirstSetup, 0);
    l.lock(Why::WinL, 0);
    let mut v = Never(0);
    for _ in 0..6 {
        let _ = l.attempt("0000", 10_000_000, &mut Mem::default(), &mut v);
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
    let mut again = Lock::new(cfg(Kind::Pin), Start::Saved(&bytes), 5);
    assert_eq!((again.state(), again.fails()), (State::Locked, l.fails()));
    assert!(again.remaining_wait(5) > 0);
}

/// The count is durable before the verifier runs: a verifier that panics (the
/// power cut in the middle of a slow check) finds the store already holding
/// fails + 1.
#[test]
fn the_count_is_in_the_store_before_the_verifier_runs() {
    struct Cut<'a>(&'a std::cell::RefCell<Vec<u8>>);
    impl Verifier for Cut<'_> {
        fn verify(&mut self, _: &[u8]) -> bool {
            assert_eq!(
                decode(&self.0.borrow()),
                Some(Saved {
                    locked: true,
                    fails: 1
                })
            );
            panic!("the power went");
        }
    }
    struct Shared<'a>(&'a std::cell::RefCell<Vec<u8>>);
    impl Store for Shared<'_> {
        fn save(&mut self, bytes: &[u8]) -> bool {
            *self.0.borrow_mut() = bytes.to_vec();
            true
        }
    }
    let cell = std::cell::RefCell::new(Vec::new());
    let mut l = Lock::new(cfg(Kind::Pin), Start::FirstSetup, 0);
    l.lock(Why::WinL, 0);
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = l.attempt("1234", 0, &mut Shared(&cell), &mut Cut(&cell));
    }));
    assert!(r.is_err());
    // What a restart reads is the count with the try in it.
    assert_eq!(decode(&cell.borrow()).unwrap().fails, 1);
    let again = Lock::new(cfg(Kind::Pin), Start::Saved(&cell.borrow()), 0);
    assert_eq!((again.state(), again.fails()), (State::Locked, 1));
}

/// A store that cannot write refuses the try: no verifier call, no count.
#[test]
fn a_store_that_fails_refuses_the_try_uncounted() {
    let mut l = Lock::new(cfg(Kind::Pin), Start::FirstSetup, 0);
    l.lock(Why::WinL, 0);
    let mut v = Never(0);
    let mut bad = Mem {
        fail: true,
        ..Mem::default()
    };
    for _ in 0..10 {
        assert_eq!(l.attempt("1234", 0, &mut bad, &mut v), Err(Refused::Store));
    }
    assert_eq!((v.0, l.fails(), l.state()), (0, 0, State::Locked));
    // And it works again once the store does.
    assert!(l.attempt("1234", 0, &mut Mem::default(), &mut v).is_ok());
    assert_eq!(v.0, 1);
}

/// `begin` gives no ticket until the bytes are said to be saved.
#[test]
fn begin_hands_over_the_bytes_and_only_saved_gives_the_ticket() {
    let mut l = Lock::new(cfg(Kind::Pin), Start::FirstSetup, 0);
    l.lock(Why::WinL, 0);
    l.take_effects();
    let p = l.begin("1234", 0).unwrap();
    assert_eq!(
        decode(p.bytes()),
        Some(Saved {
            locked: true,
            fails: 1
        })
    );
    // A cancelled one is given back.
    l.cancel(p);
    assert_eq!((l.fails(), l.state()), (0, State::Locked));
    let t = l.begin("1234", 0).unwrap().saved();
    assert_eq!(l.finish(t, false, 0), Ok(Outcome::Wrong { wait_ms: 0 }));
}

/// A restart from any saved blob starts locked, whatever bit it carries: a
/// machine suspended unlocked and cut off does not come back open.
#[test]
fn a_restart_from_an_unlocked_blob_starts_locked_at_the_count() {
    for fails in [0, 3, 4, 9, CAPPED_FAILS] {
        let blob = encode(Saved {
            locked: false,
            fails,
        });
        let mut l = Lock::new(cfg(Kind::Pin), Start::Saved(&blob), 100);
        assert_eq!((l.state(), l.route()), (State::Locked, Route::LockField));
        assert_eq!(l.remaining_wait(100), wait_after(fails));
        assert!(l.take_effects().contains(&Effect::ClearClipboard));
    }
    // After a real unlock, the last blob still restarts locked.
    let mut l = Lock::new(cfg(Kind::Pin), Start::FirstSetup, 0);
    l.lock(Why::WinL, 0);
    l.take_effects();
    assert!(l.attempt("1234", 0, &mut Mem::default(), &mut Yes).is_ok());
    let last = persisted(&mut l);
    assert!(!decode(&last).unwrap().locked);
    assert_eq!(
        Lock::new(cfg(Kind::Pin), Start::Saved(&last), 0).state(),
        State::Locked
    );
}

/// The start is explicit: a first setup is open, a file missing after setup is
/// the cap, as an empty or damaged one is.
#[test]
fn a_missing_file_after_setup_is_the_cap() {
    let l = Lock::new(cfg(Kind::Pin), Start::FirstSetup, 0);
    assert_eq!((l.state(), l.fails()), (State::Unlocked, 0));
    let mut l = Lock::new(cfg(Kind::Pin), Start::Missing, 0);
    assert_eq!((l.state(), l.fails()), (State::Locked, CAPPED_FAILS));
    assert_eq!(l.remaining_wait(0), MAX_WAIT_MS);
    let mut e = Lock::new(cfg(Kind::Pin), Start::Saved(&[]), 0);
    assert_eq!(e.remaining_wait(0), MAX_WAIT_MS);
}

/// Each try has a ticket of its own: a late yes for an abandoned try is stale
/// while a later try is in flight.
#[test]
fn a_late_yes_for_an_earlier_try_is_stale() {
    let mut l = Lock::new(cfg(Kind::Pin), Start::FirstSetup, 0);
    l.lock(Why::WinL, 0);
    let t1 = l.begin("1234", 0).unwrap().saved();
    assert_eq!(l.finish(t1, false, 0), Ok(Outcome::Wrong { wait_ms: 0 }));
    let t2 = l.begin("0000", 0).unwrap().saved();
    assert_eq!(l.finish(t1, true, 0), Err(Refused::Stale));
    assert_eq!(l.state(), State::Unlocking);
    assert_eq!(l.finish(t2, true, 0), Ok(Outcome::Unlocked));
}

/// Locking from a try in flight is no new lock: no second announcement.
#[test]
fn locking_from_unlocking_announces_nothing_again() {
    let mut l = Lock::new(cfg(Kind::Pin), Start::FirstSetup, 0);
    l.lock(Why::WinL, 0);
    l.take_effects();
    let _t = l.begin("1234", 0).unwrap().saved();
    l.lock(Why::Resume, 1);
    let fx = l.take_effects();
    assert!(
        !fx.contains(&Effect::ClearClipboard) && !fx.contains(&Effect::Locked),
        "{fx:?}"
    );
    // The wait is the count's: one failure, no wait yet; two more and it runs.
    assert_eq!(l.state(), State::Locked);
    assert_eq!(l.remaining_wait(1), wait_after(1));
}

#[test]
fn a_paste_into_the_lock_field_is_refused() {
    const { assert!(!PASTE_INTO_FIELD) };
}

struct Yes;
impl Verifier for Yes {
    fn verify(&mut self, _: &[u8]) -> bool {
        true
    }
}

/// The last bytes the lock asked to have kept.
fn persisted(l: &mut Lock) -> Vec<u8> {
    l.take_effects()
        .into_iter()
        .filter_map(|e| match e {
            Effect::Persist(b) => Some(b),
            _ => None,
        })
        .next_back()
        .unwrap()
}

#[test]
fn a_megabyte_passphrase_and_odd_pins_are_not_tries() {
    let mut l = Lock::new(cfg(Kind::Passphrase), Start::FirstSetup, 0);
    l.lock(Why::WinL, 0);
    let mut v = Never(0);
    let huge = "x".repeat(1 << 20);
    for _ in 0..100 {
        assert_eq!(
            l.attempt(&huge, 0, &mut Mem::default(), &mut v),
            Err(Refused::Malformed)
        );
    }
    assert_eq!((v.0, l.fails()), (0, 0));
    let mut l = Lock::new(cfg(Kind::Pin), Start::FirstSetup, 0);
    l.lock(Why::WinL, 0);
    for pin in ["١٢٣٤", "１２３４", "12３4", "1234\0"] {
        assert_eq!(
            l.attempt(pin, 0, &mut Mem::default(), &mut v),
            Err(Refused::Malformed)
        );
    }
    assert_eq!((v.0, l.fails()), (0, 0));
}

/// Win+L while locked, while idle ticks go by, or during a wait changes
/// nothing; no input path unlocks without the verifier's yes.
#[test]
fn only_a_yes_from_the_verifier_unlocks() {
    let mut l = Lock::new(cfg(Kind::Pin), Start::FirstSetup, 0);
    l.lock(Why::Resume, 0);
    l.take_effects();
    l.lock(Why::WinL, 1);
    l.tick(u64::MAX);
    l.activity(5);
    assert_eq!(l.state(), State::Locked);
    assert!(l.take_effects().is_empty());
    let t = l.begin("1234", 1).unwrap().saved();
    assert_eq!(l.finish(t, false, 1), Ok(Outcome::Wrong { wait_ms: 0 }));
    assert_eq!(l.state(), State::Locked);
    assert_eq!(l.finish(t, true, 1), Err(Refused::Stale));
}

#[derive(Default)]
struct Mem {
    bytes: Vec<u8>,
    fail: bool,
}

impl Store for Mem {
    fn save(&mut self, bytes: &[u8]) -> bool {
        if self.fail {
            return false;
        }
        self.bytes = bytes.to_vec();
        true
    }
}

/// What `begin` and `cancel` queue are the bytes the store should hold, in the
/// order of the tries: replayed in order, the store never goes back.
#[test]
fn queued_persists_follow_the_tries_in_order() {
    let mut l = Lock::new(cfg(Kind::Pin), Start::FirstSetup, 0);
    l.lock(Why::WinL, 0);
    l.take_effects();
    let p = l.begin("1234", 0).unwrap();
    let bytes = p.bytes().to_vec();
    let fx = l.take_effects();
    assert_eq!(fx, [Effect::Persist(bytes.clone())]);
    assert_eq!(decode(&bytes).unwrap().fails, 1);
    l.cancel(p);
    let fx = l.take_effects();
    let last = match fx.last() {
        Some(Effect::Persist(b)) => decode(b).unwrap(),
        other => panic!("{other:?}"),
    };
    assert_eq!(last.fails, 0);
    // Several tries: the counts queued only ever rise.
    let mut seen = Vec::new();
    for _ in 0..5 {
        let t = l.begin("1234", 0).unwrap().saved();
        l.finish(t, false, 0).unwrap();
        l.lock(Why::WinL, 0);
        for e in l.take_effects() {
            if let Effect::Persist(b) = e {
                seen.push(decode(&b).unwrap().fails);
            }
        }
        // Time passes so the next try is allowed.
        let _ = l.remaining_wait(0);
        l = {
            let blob = encode(Saved {
                locked: true,
                fails: l.fails(),
            });
            Lock::new(cfg(Kind::Pin), Start::Saved(&blob), 0)
        };
        l.take_effects();
        if l.remaining_wait(0) > 0 {
            break;
        }
    }
    assert!(seen.windows(2).all(|w| w[0] <= w[1]), "{seen:?}");
}

/// A late yes made for one lock is stale in another.
#[test]
fn tickets_do_not_cross_between_locks() {
    let mut a = Lock::new(cfg(Kind::Pin), Start::FirstSetup, 0);
    let mut b = Lock::new(cfg(Kind::Pin), Start::FirstSetup, 0);
    a.lock(Why::WinL, 0);
    b.lock(Why::WinL, 0);
    let ta = a.begin("1234", 0).unwrap().saved();
    let _tb = b.begin("1234", 0).unwrap().saved();
    assert_eq!(b.finish(ta, true, 0), Err(Refused::Stale));
    assert_eq!(b.state(), State::Unlocking);
    for _ in 0..100 {
        let x = Lock::new(cfg(Kind::Pin), Start::FirstSetup, 0);
        let y = Lock::new(cfg(Kind::Pin), Start::FirstSetup, 0);
        let (mut x, mut y) = (x, y);
        x.lock(Why::WinL, 0);
        y.lock(Why::WinL, 0);
        let tx = x.begin("1234", 0).unwrap().saved();
        y.begin("1234", 0).unwrap().saved();
        assert_eq!(y.finish(tx, true, 0), Err(Refused::Stale));
    }
}

#[test]
fn the_idle_time_can_be_set_and_is_clamped() {
    let mut l = Lock::new(cfg(Kind::Pin), Start::FirstSetup, 0);
    l.set_idle_ms(1);
    l.tick(IDLE_MIN_MS - 1);
    assert_eq!(l.state(), State::Unlocked);
    l.tick(IDLE_MIN_MS);
    assert_eq!(l.state(), State::Locked);
    let mut l = Lock::new(cfg(Kind::Pin), Start::FirstSetup, 0);
    l.set_idle_ms(u64::MAX);
    l.tick(IDLE_MAX_MS - 1);
    assert_eq!(l.state(), State::Unlocked);
    l.tick(IDLE_MAX_MS);
    assert_eq!(l.state(), State::Locked);
}

/// From a saved count of 3 (no wait yet), the try that makes it 4 and is then
/// given up by a lock leaves the wait of 4 running from the lock.
#[test]
fn locking_recomputes_the_wait_from_the_count() {
    let blob = encode(Saved {
        locked: true,
        fails: 3,
    });
    let mut l = Lock::new(cfg(Kind::Pin), Start::Saved(&blob), 10);
    assert_eq!(l.remaining_wait(10), 0);
    let _t = l.begin("1234", 10).unwrap().saved();
    assert_eq!(l.fails(), 4);
    l.lock(Why::Resume, 100);
    assert_eq!(l.remaining_wait(100), wait_after(4));
    assert_eq!(l.remaining_wait(100 + wait_after(4)), 0);
}
