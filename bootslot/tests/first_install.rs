//! A person's first days on a fresh install, in sittings too short for
//! probation (ADR 0008 §5: 20 replies and 10 minutes, or 40 idle minutes).
//! Every start came up, and still the seventh stayed in R for good: each spent
//! a try, nothing gave one back, and both slots hold the one release.

use bootslot::{
    InR, Nv, Reason, Slot, TRIES, boot, commit, commits_at_up, install, r_boots, rebuild,
    restart_into, stage_begin, stage_end, up,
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
    // Even one that names the running release again.
    for release in [RELEASE, RELEASE + 1] {
        let mut nv = nv;
        stage_end(&mut nv, Slot::B, release);
        restart_into(&mut nv, Slot::B);
        for _ in 0..TRIES {
            assert_eq!(short_sitting(&mut nv), Slot::B);
            assert!(!nv.record.slot(Slot::B).successful);
        }
        assert_eq!(short_sitting(&mut nv), Slot::A);
        assert_eq!(nv.record.min_release_seq, RELEASE);
    }
}

/// A record rebuilt from two releases, or from one slot alone, keeps probation
/// too: only two copies of one release leave nothing to choose between.
#[test]
fn a_rebuilt_record_that_is_no_first_install_still_needs_probation() {
    for (a, b, armed) in [
        (Some(4), Some(6), Slot::B),
        (Some(6), Some(4), Slot::A),
        (Some(4), None, Slot::A),
    ] {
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
