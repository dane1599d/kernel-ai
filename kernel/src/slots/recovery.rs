//! R's side of the boot lever (ADR 0008 section 4): what it arms by itself, what
//! the person reads when it stays up, and the restart they ask for there.

use super::{
    Unread, describe, entry_id, finish, lever, own_release, read_record, this_slot, write_arm,
    write_record,
};
use crate::{log, slot_volume};
use alloc::string::String;
use bootslot::{ArmFailed, InR, Nv, Record, Slot};
use core::sync::atomic::{AtomicBool, Ordering};

/// The firmware refused what R's lever decided this boot, so its next boot
/// finds the same record.
static NOT_STORED: AtomicBool = AtomicBool::new(false);

/// R's lever, before user space starts: a boot of R that arms a slot resets
/// here, and one that stays up can say so from the desktop's first frame.
/// Nothing in A or B, whose lever waits for their checks, nor in a self-test
/// that runs none (`test=files` on `os-4k`'s boots 3 and 4).
pub fn before_user_space() {
    if this_slot() == Some(Slot::R) && crate::watchdog::lever_runs() {
        lever(false);
    }
}

/// `desktop`'s words for [`kabi::recovery::notice`], in R once it stays up.
pub fn words() -> Option<String> {
    let files = crate::block::has_partition(diskmap::KAI_DATA_TYPE);
    let stored = !NOT_STORED.load(Ordering::SeqCst);
    (this_slot()? == Slot::R).then(|| kabi::recovery::words(restart_helps(), stored, files))
}

/// Whether a restart may start a slot: [`start_again`] finds one, or what R
/// decided was not stored (or not read), and its next boot tries once more.
fn restart_helps() -> bool {
    match read_record() {
        Ok(Some(record)) => {
            record.armed.is_some() || bootslot::start_again(&mut in_r_with(record)).is_some()
        }
        Ok(None) => {
            let ((a, b), floor) = (slot_volume::releases(), own_release().map_or(0, |r| r.0));
            bootslot::rebuild(&mut Nv::default(), a, b, floor).is_some()
        }
        Err(unread) => unread == Unread::Firmware,
    }
}

/// `record` as R runs on it: Limine took the one-shot, if there was one.
fn in_r_with(record: Record) -> Nv {
    Nv {
        record,
        one_shot: None,
    }
}

/// POWER_REBOOT in R, which only the shell calls and only after the person
/// allowed it: once R has given up, a slot is armed again
/// ([`bootslot::start_again`]). The caller holds SETTING. A watchdog's reset, a
/// fault and a power cut never come here, so R stays up after those.
pub(super) fn start_again() {
    if this_slot() != Some(Slot::R) {
        return;
    }
    let Ok(Some(record)) = read_record() else {
        return;
    };
    let before = in_r_with(record);
    let mut nv = before;
    let Some(slot) = bootslot::start_again(&mut nv) else {
        return;
    };
    log!(
        "slots: a restart asked for in recovery arms {} again ({})",
        entry_id(slot),
        describe(&nv.record, slot)
    );
    if let Err(ArmFailed::Record(error) | ArmFailed::OneShot(error)) = write_arm(&before, &nv, slot)
    {
        log!("slots: SetVariable failed: {error:?}");
    }
}

/// What R does by itself: arms a slot and resets, or returns and stays up.
pub(super) fn in_r(had_record: bool, before: Nv, mut nv: Nv) {
    let decision = if had_record {
        bootslot::r_boots(&mut nv)
    } else {
        // Each slot's own release, not R's: R's is the floor (ADR 0008 §4, H7-14).
        let ((a, b), floor) = (slot_volume::releases(), own_release().map_or(0, |r| r.0));
        let Some(armed) = bootslot::rebuild(&mut nv, a, b, floor) else {
            log!("slots: no record; kai-a {a:?}, kai-b {b:?}, R's release {floor}; R stays up");
            return;
        };
        match (a, b) {
            (Some(a), Some(b)) if a == b => log!(
                "slots: in R with no record: installed release {a} in kai-a and kai-b as trials"
            ),
            _ => {
                log!("slots: in R with no record: rebuilt from boot/slot: kai-a {a:?}, kai-b {b:?}")
            }
        }
        InR::Arm(armed)
    };
    match decision {
        InR::Arm(slot) => {
            log!(
                "slots: R arms {} ({})",
                entry_id(slot),
                describe(&nv.record, slot)
            );
            match write_arm(&before, &nv, slot) {
                // Nothing R writes sticks: a reset would only bring it back
                // to the same record, so it stays up.
                Err(ArmFailed::Record(error)) => {
                    log!("slots: SetVariable failed: {error:?}; R stays up");
                    NOT_STORED.store(true, Ordering::SeqCst);
                }
                Err(ArmFailed::OneShot(error)) => finish(&nv, Err(error)),
                Ok(()) => finish(&nv, Ok(())),
            }
        }
        InR::Stay => {
            log!("slots: nothing bootable; R stays up");
            if let Err(error) = write_record(&before, &nv) {
                log!("slots: SetVariable failed: {error:?}");
                NOT_STORED.store(true, Ordering::SeqCst);
            }
        }
    }
}
