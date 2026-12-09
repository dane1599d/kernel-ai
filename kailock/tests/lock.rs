use kailock::*;

pub struct Pin(pub &'static str, pub u32);
impl Verifier for Pin {
    fn verify(&mut self, secret: &[u8]) -> bool {
        self.1 += 1;
        secret == self.0.as_bytes()
    }
}

pub fn cfg() -> Config {
    Config {
        kind: Kind::Pin,
        idle_ms: 60_000,
    }
}

#[test]
fn idle_win_l_and_resume_lock_and_clear_the_clipboard() {
    for why in [Why::Idle, Why::WinL, Why::Resume] {
        let mut l = Lock::new(cfg(), Start::FirstSetup, 0);
        assert!(
            l.take_effects()
                .iter()
                .all(|e| matches!(e, Effect::Persist(_)))
        );
        assert_eq!(l.route(), Route::Desktop);
        if why == Why::Idle {
            l.activity(1_000);
            l.tick(60_999);
            assert_eq!(l.state(), State::Unlocked);
            l.tick(61_000);
        } else {
            l.lock(why, 5);
        }
        assert_eq!(l.state(), State::Locked);
        assert_eq!(l.route(), Route::LockField);
        let fx = l.take_effects();
        assert_eq!(&fx[..2], [Effect::ClearClipboard, Effect::Locked]);
        // Locking again is no change and clears nothing more.
        l.lock(Why::WinL, 70_000);
        assert!(l.take_effects().is_empty());
    }
}

#[test]
fn the_right_secret_unlocks_and_the_count_goes() {
    let mut l = Lock::new(cfg(), Start::FirstSetup, 0);
    l.lock(Why::WinL, 0);
    let mut v = Pin("2468", 0);
    assert_eq!(
        l.attempt("1111", 1, &mut Mem::default(), &mut v),
        Ok(Outcome::Wrong { wait_ms: 0 })
    );
    assert_eq!(
        l.attempt("2468", 2, &mut Mem::default(), &mut v),
        Ok(Outcome::Unlocked)
    );
    assert_eq!(
        (l.state(), l.fails(), l.route()),
        (State::Unlocked, 0, Route::Desktop)
    );
    assert!(l.take_effects().contains(&Effect::Unlocked));
    assert_eq!(
        l.attempt("2468", 3, &mut Mem::default(), &mut v),
        Err(Refused::NotLocked)
    );
}

#[test]
fn the_wait_schedule_doubles_to_a_cap() {
    let w: Vec<u64> = (0..=10).map(wait_after).collect();
    assert_eq!(&w[..4], [0, 0, 0, 0]);
    assert_eq!(&w[4..8], [5_000, 10_000, 20_000, 40_000]);
    assert!(w.windows(2).all(|p| p[0] <= p[1]));
    assert_eq!(wait_after(u32::MAX), MAX_WAIT_MS);
    assert_eq!(wait_after(CAPPED_FAILS), MAX_WAIT_MS);
}

#[test]
fn a_try_inside_the_wait_is_refused_unchecked_and_uncounted() {
    let mut l = Lock::new(cfg(), Start::FirstSetup, 0);
    l.lock(Why::WinL, 0);
    let mut v = Pin("2468", 0);
    for _ in 0..3 {
        l.attempt("0000", 0, &mut Mem::default(), &mut v).unwrap();
    }
    assert_eq!(
        l.attempt("0000", 0, &mut Mem::default(), &mut v),
        Ok(Outcome::Wrong { wait_ms: 5_000 })
    );
    let calls = v.1;
    assert_eq!(
        l.attempt("2468", 4_999, &mut Mem::default(), &mut v),
        Err(Refused::Wait { remaining_ms: 1 })
    );
    assert_eq!((v.1, l.fails()), (calls, 4));
    assert_eq!(
        l.attempt("2468", 5_000, &mut Mem::default(), &mut v),
        Ok(Outcome::Unlocked)
    );
}

#[test]
fn input_goes_only_to_the_lock_field_while_locked_or_checking() {
    let mut l = Lock::new(cfg(), Start::FirstSetup, 0);
    l.lock(Why::WinL, 0);
    assert_eq!(l.route(), Route::LockField);
    let t = l.begin("1234", 1).unwrap().saved();
    assert_eq!(l.state(), State::Unlocking);
    assert_eq!(l.route(), Route::LockField);
    assert_eq!(l.begin("1234", 1).err(), Some(Refused::Busy));
    l.finish(t, true, 2).unwrap();
    assert_eq!(l.route(), Route::Desktop);
}

#[test]
fn win_l_during_an_unlock_keeps_the_screen_locked_and_the_try_counted() {
    let mut l = Lock::new(cfg(), Start::FirstSetup, 0);
    l.lock(Why::WinL, 0);
    l.take_effects();
    let t = l.begin("1234", 1).unwrap().saved();
    l.lock(Why::WinL, 2);
    // The screen never left the locked state: nothing is announced again.
    assert!(!l.take_effects().contains(&Effect::ClearClipboard));
    // The answer comes late, and it is yes: it is not taken.
    assert_eq!(l.finish(t, true, 3), Err(Refused::Stale));
    assert_eq!((l.state(), l.fails()), (State::Locked, 1));
    // A new try works, and the old ticket still does not.
    let t2 = l.begin("1234", 4).unwrap().saved();
    assert_eq!(l.finish(t, true, 5), Err(Refused::Stale));
    assert_eq!(l.finish(t2, true, 5), Ok(Outcome::Unlocked));
}

#[test]
fn a_pin_and_a_passphrase_are_checked_by_their_rules() {
    assert!(Kind::Pin.accepts("1234") && Kind::Pin.accepts("123456789012"));
    for bad in [
        "",
        "123",
        "1234567890123",
        "12a4",
        "١٢٣٤",
        "１２３４",
        "12 4",
        "12\n4",
    ] {
        assert!(!Kind::Pin.accepts(bad), "{bad:?}");
    }
    assert!(Kind::Passphrase.accepts("pässwörd ✓"));
    assert!(!Kind::Passphrase.accepts("") && !Kind::Passphrase.accepts("a\0b"));
    assert!(Kind::Passphrase.accepts(&"a".repeat(PASSPHRASE_MAX)));
    assert!(!Kind::Passphrase.accepts(&"a".repeat(PASSPHRASE_MAX + 1)));
}

#[test]
fn idle_is_held_between_its_limits_and_activity_defers_it() {
    let mut l = Lock::new(
        Config {
            kind: Kind::Pin,
            idle_ms: 1,
        },
        Start::FirstSetup,
        0,
    );
    l.tick(IDLE_MIN_MS - 1);
    assert_eq!(l.state(), State::Unlocked);
    l.activity(4_000);
    l.tick(IDLE_MIN_MS + 3_999);
    assert_eq!(l.state(), State::Unlocked);
    l.tick(IDLE_MIN_MS + 4_000);
    assert_eq!(l.state(), State::Locked);
    let mut l = Lock::new(
        Config {
            kind: Kind::Pin,
            idle_ms: u64::MAX,
        },
        Start::FirstSetup,
        0,
    );
    l.tick(IDLE_MAX_MS);
    assert_eq!(l.state(), State::Locked);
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
