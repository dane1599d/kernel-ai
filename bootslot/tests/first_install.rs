//! A person's first days on a fresh install, in sittings too short for
//! probation (ADR 0008 §5: 20 replies and 10 minutes, or 40 idle minutes).
//! Every start came up, and still the seventh stayed in R for good: each spent
//! a try, nothing gave one back, and both slots hold the one release.

use bootslot::{
    InR, MAX_FAILURES, Nv, Reason, Slot, TRIES, boot, commit, commits_at_up, install, r_boots,
    rebuild, restart_into, rollback, stage_begin, stage_end, start_again, up,
};

const RELEASE: u32 = 4;
const EPOCH: u32 = 2;

/// One press of the power button, then a clean power-off before probation's
/// end: the slot the person gets. R's pass that arms a slot restarts by
/// itself, so R is the answer only when it stays up.
fn short_sitting(nv: &mut Nv) -> Slot {
    loop {
        let slot = boot(nv);
        if slot != Slot::R {
            up(nv, slot);
            if commits_at_up(&nv.record, slot) {
                commit(nv, slot, EPOCH);
            }
            return slot;
        }
        if r_boots(nv) == InR::Stay {
            return Slot::R;
        }
    }
}

fn fresh() -> Nv {
    let mut nv = Nv::default();
    install(&mut nv, RELEASE);
    nv
}

#[test]
fn short_sittings_never_leave_a_first_install_in_recovery() {
    let mut nv = fresh();
    for start in 1..=4 * TRIES {
        assert_eq!(short_sitting(&mut nv), Slot::A, "start {start}");
        assert!(nv.record.slot(Slot::A).successful, "start {start}");
        // What probation's commit raises them to.
        let floors = (nv.record.min_release_seq, nv.record.min_epoch);
        assert_eq!(floors, (RELEASE, EPOCH), "start {start}");
    }
}

/// A power cut before *up*, `times` starts in a row: whether R still arms a
/// slot at the end.
fn cut_before_up(nv: &mut Nv, times: u8) -> InR {
    let mut last = InR::Stay;
    for _ in 0..times {
        let slot = boot(nv);
        assert_ne!(slot, Slot::R, "R restarts by itself");
        assert_eq!(boot(nv), Slot::R, "nothing armed it before *up*");
        last = r_boots(nv);
    }
    last
}

/// kai-a was kept at the first start, then never comes up again: R moves to
/// kai-b, the same release and untouched, and short sittings do not spend it.
#[test]
fn the_other_copy_takes_over_when_the_kept_one_stops_coming_up() {
    let mut nv = fresh();
    assert_eq!(short_sitting(&mut nv), Slot::A);
    assert_eq!(cut_before_up(&mut nv, MAX_FAILURES), InR::Arm(Slot::B));
    for start in 1..=4 * TRIES {
        assert_eq!(short_sitting(&mut nv), Slot::B, "start {start}");
        assert!(nv.record.slot(Slot::B).successful, "start {start}");
    }
    // Now kai-b stops. Its good starts gave kai-a its failures back, so R
    // tries kai-a again; when neither comes up R stays, where a person can
    // reach it, and does not pass between the two for ever.
    assert_eq!(cut_before_up(&mut nv, MAX_FAILURES), InR::Arm(Slot::A));
    assert_eq!(cut_before_up(&mut nv, MAX_FAILURES), InR::Stay);
}

/// Neither copy comes up after the first start: R stays once kai-b has spent
/// its tries and kai-a has had one start more.
#[test]
fn a_kept_slot_and_a_copy_that_never_comes_up_end_in_recovery() {
    let mut nv = fresh();
    assert_eq!(short_sitting(&mut nv), Slot::A);
    let starts = MAX_FAILURES + TRIES;
    assert_eq!(cut_before_up(&mut nv, starts), InR::Arm(Slot::A));
    assert_eq!(cut_before_up(&mut nv, 1), InR::Stay);
}

/// kai-a never comes up: kai-b, the same release, does, and is the one kept.
#[test]
fn the_other_copy_commits_when_the_first_never_comes_up() {
    let mut nv = fresh();
    for _ in 0..TRIES {
        assert_eq!(boot(&mut nv), Slot::A);
        assert_eq!(boot(&mut nv), Slot::R, "nothing armed it before *up*");
        r_boots(&mut nv);
    }
    assert_eq!(nv.record.slot(Slot::A).reason, Reason::Unbootable);
    for _ in 0..4 * TRIES {
        assert_eq!(short_sitting(&mut nv), Slot::B);
    }
    assert!(nv.record.slot(Slot::B).successful);
}

/// An update beside the release that worked stays on probation: short sittings
/// spend its tries, and the machine goes back.
#[test]
fn an_update_still_needs_probation() {
    let mut nv = fresh();
    short_sitting(&mut nv);
    stage_begin(&mut nv, Slot::B);
    assert!(!commits_at_up(&nv.record, Slot::B), "being written");
    stage_end(&mut nv, Slot::B, RELEASE + 1);
    restart_into(&mut nv, Slot::B);
    for _ in 0..TRIES {
        assert_eq!(short_sitting(&mut nv), Slot::B);
        assert!(!nv.record.slot(Slot::B).successful);
    }
    assert_eq!(short_sitting(&mut nv), Slot::A);
    assert_eq!(nv.record.min_release_seq, RELEASE);
}

/// kai-a stops coming up while an update waits on trial in kai-b: R stays, as
/// ADR 0008 §4 has it, and never moves to the release nobody has kept.
#[test]
fn a_kept_slot_never_falls_back_to_an_update_on_trial() {
    let mut nv = fresh();
    short_sitting(&mut nv);
    stage_begin(&mut nv, Slot::B);
    stage_end(&mut nv, Slot::B, RELEASE + 1);
    restart_into(&mut nv, Slot::B);
    assert_eq!(short_sitting(&mut nv), Slot::B);
    assert!(rollback(&mut nv, Slot::B));
    assert_eq!(cut_before_up(&mut nv, MAX_FAILURES), InR::Stay);
}

/// A record rebuilt from two releases keeps probation too: the older one is
/// there to go back to.
#[test]
fn a_rebuilt_record_of_two_releases_still_needs_probation() {
    for (a, b, armed) in [(Some(4), Some(6), Slot::B), (Some(6), Some(4), Slot::A)] {
        let mut nv = Nv::default();
        assert_eq!(rebuild(&mut nv, a, b, 0), Some(armed));
        assert_eq!(short_sitting(&mut nv), armed);
        assert!(
            !nv.record.slot(armed).successful,
            "kai-a {a:?}, kai-b {b:?}"
        );
    }
    assert!(!commits_at_up(&fresh().record, Slot::R), "R never commits");
}

/// The firmware's variables were lost while kai-b held no release, after an
/// update that was refused or cut off: short sittings keep kai-a, with the
/// floors of any commit, and the next update beside it is on probation.
#[test]
fn short_sittings_never_leave_a_slot_alone_in_recovery() {
    let mut nv = Nv::default();
    assert_eq!(rebuild(&mut nv, Some(RELEASE), None, 0), Some(Slot::A));
    for start in 1..=4 * TRIES {
        assert_eq!(short_sitting(&mut nv), Slot::A, "start {start}");
        let floors = (nv.record.min_release_seq, nv.record.min_epoch);
        assert_eq!(floors, (RELEASE, EPOCH), "start {start}");
    }
    stage_begin(&mut nv, Slot::B);
    assert!(!commits_at_up(&nv.record, Slot::B), "being written");
    stage_end(&mut nv, Slot::B, RELEASE + 1);
    assert!(!commits_at_up(&nv.record, Slot::B), "on trial");
}

/// Both copies of a kept release spent their starts, so R gave up. It stays
/// up however often it is reset, until the person restarts it there: then each
/// copy has its three starts again, and one that comes up is kept as before.
#[test]
fn a_restart_asked_for_in_recovery_gives_both_kept_copies_their_starts_again() {
    let mut nv = fresh();
    short_sitting(&mut nv);
    cut_before_up(&mut nv, MAX_FAILURES);
    assert_eq!(short_sitting(&mut nv), Slot::B);
    let gave_up = |nv: &mut Nv| {
        cut_before_up(nv, MAX_FAILURES);
        assert_eq!(cut_before_up(nv, MAX_FAILURES), InR::Stay);
    };
    gave_up(&mut nv);
    for _ in 0..10 {
        assert_eq!(boot(&mut nv), Slot::R, "a reset or a power cut in R");
        assert_eq!(r_boots(&mut nv), InR::Stay);
    }
    assert_eq!(start_again(&mut nv), Some(Slot::A), "one release: kai-a");
    gave_up(&mut nv);
    assert_eq!(start_again(&mut nv), Some(Slot::A));
    assert_eq!(short_sitting(&mut nv), Slot::A);
    assert_eq!(nv.record.min_release_seq, RELEASE);
}

/// What a restart in R never starts: a trial out of tries, a slot half
/// written, one below the floors. With nothing else, the record stays as it is.
#[test]
fn a_restart_in_recovery_starts_only_a_slot_that_may_boot() {
    let kept = |nv: &mut Nv, slot, release| {
        stage_end(nv, slot, release);
        commit(nv, slot, EPOCH);
        nv.record.armed = None;
    };
    // The newest of two kept ones, and a kept one before a newer trial.
    let mut nv = Nv::default();
    kept(&mut nv, Slot::A, RELEASE);
    stage_end(&mut nv, Slot::B, RELEASE + 1);
    assert_eq!(start_again(&mut nv.clone()), Some(Slot::A));
    nv.record.slots[Slot::B as usize].successful = true;
    assert_eq!(start_again(&mut nv.clone()), Some(Slot::B));
    // With a slot still armed, R itself counts its start.
    nv.record.armed = Some(Slot::A);
    assert_eq!(start_again(&mut nv), None);

    for refused in [Reason::Unbootable, Reason::Updating, Reason::None] {
        let mut nv = Nv::default();
        stage_end(&mut nv, Slot::A, RELEASE);
        nv.record.slots[Slot::A as usize].reason = refused;
        nv.record.min_release_seq = RELEASE + u32::from(refused == Reason::None);
        let before = nv;
        assert_eq!(start_again(&mut nv), None, "{refused:?}");
        assert_eq!(nv, before);
    }
}

/// kai-a, kept, was given up after three failed starts, and kai-b, its copy, is
/// kept in its place: a commit clears both slots' failures, as an *up* does.
#[test]
fn a_commit_clears_both_slots_failures() {
    let mut nv = fresh();
    short_sitting(&mut nv);
    assert_eq!(cut_before_up(&mut nv, MAX_FAILURES), InR::Arm(Slot::B));
    assert_eq!(nv.record.slot(Slot::A).failures, MAX_FAILURES);
    commit(&mut nv, Slot::B, EPOCH);
    assert_eq!(nv.record.slot(Slot::A).failures, 0);
}
