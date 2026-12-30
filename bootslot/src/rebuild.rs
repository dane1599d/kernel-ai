//! *R boots* with no record (a fresh install, or NVRAM cleared): the record
//! rebuilt from each system slot's `boot/slot` (ADR 0008 §4), newest clean
//! `release_seq` first, and the other slot next if the newest spends its
//! tries before anything commits ([`fallback`]). Bug hunt 7, H7-14: the record
//! was once rebuilt as both slots at R's own release, A armed, so a retired
//! older slot booted and committed, and a newer committed one was never armed.

use crate::{Nv, Reason, Record, Slot, SlotState, arm, forgive, may_boot, stage_end};

/// The rebuilt record: `a` and `b` the `release_seq` each slot's `boot/slot`
/// names, `None` for one R could not read. `floor` is R's own release: R is
/// written only from a release this machine committed (ADR 0008 §1), so the
/// floor that was lost is at least that, and a slot below it is never armed.
/// Each slot with a record at or above `floor` is a trial of its own release,
/// the newer above the older (A above B on a tie), and the newer is armed;
/// any other slot is Unbootable. Nothing is committed and the record's floors
/// stay 0 until a slot commits: at its first *up* with no other release to go
/// back to ([`commits_at_up`](crate::commits_at_up)), else after probation. The
/// slot armed, or `None` when no slot qualifies and R stays up.
pub fn rebuild(nv: &mut Nv, a: Option<u32>, b: Option<u32>, floor: u32) -> Option<Slot> {
    nv.record = Record::default();
    let (a, b) = (a.filter(|&s| s >= floor), b.filter(|&s| s >= floor));
    let release = |slot| if slot == Slot::A { a } else { b };
    for slot in [Slot::A, Slot::B] {
        if release(slot).is_none() {
            *nv.record.slot_mut(slot) = SlotState {
                reason: Reason::Unbootable,
                ..SlotState::default()
            };
        }
    }
    let newest = match (a, b) {
        (Some(a), Some(b)) if b > a => Slot::B,
        (Some(_), _) => Slot::A,
        (None, Some(_)) => Slot::B,
        (None, None) => return None,
    };
    // The older first, so the newer is staged above it.
    for slot in [newest.other()?, newest] {
        if let Some(release_seq) = release(slot) {
            stage_end(nv, slot, release_seq);
        }
    }
    arm(nv, newest);
    Some(newest)
}

/// [`rebuild`] for a disk whose slots both hold R's own `release_seq`: both
/// trials, A above B, and A armed.
pub fn install(nv: &mut Nv, release_seq: u32) {
    rebuild(nv, Some(release_seq), Some(release_seq), release_seq);
}

/// What R arms after `slot` is given up: the other committed slot; or the
/// other slot as long as it may boot, its own tries bounding the loop, while
/// nothing has committed since a rebuild (neither slot successful) or when it
/// holds `slot`'s own release. Without the first, a rebuild that armed a newer
/// slot whose update had failed would leave the older one, good but now a
/// trial, never booted again; without the second, a first install's untouched
/// copy. A newer trial beside a committed slot is not armed (ADR 0008 §4).
pub(crate) fn fallback(record: &Record, slot: Slot) -> Option<Slot> {
    record.other_successful(slot).or_else(|| {
        let other = slot.other()?;
        let committed = [Slot::A, Slot::B]
            .iter()
            .any(|&s| record.slot(s).successful);
        ((!committed || record.same_release(slot)) && may_boot(record, other)).then_some(other)
    })
}

/// *start again*: the person typed a restart in R after R gave up (nothing is
/// armed), and never R by itself, so no loop runs without them. Arms the best
/// slot that may boot, a kept one first and the newest among equals, with both
/// slots' failures cleared: the other kept copy gets its turn too if this one
/// still never comes up. A trial out of tries stays retired (ADR 0008 §4). With
/// a slot armed it changes nothing: R's next boot counts that one.
pub fn start_again(nv: &mut Nv) -> Option<Slot> {
    let record = &nv.record;
    let best = [Slot::B, Slot::A]
        .into_iter()
        .filter(|&slot| record.armed.is_none() && may_boot(record, slot))
        .max_by_key(|&slot| (record.slot(slot).successful, record.slot(slot).release_seq))?;
    forgive(&mut nv.record);
    arm(nv, best);
    Some(best)
}
