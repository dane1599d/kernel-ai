//! U, updates and the trust root: `kaituf`, `bootslot`, `updated` (ADR 0008).
//!
//! The boot lever on the R/A/B slot disk. One case boots
//! fourteen times on one variable store, each boot a `then` of the one before,
//! and every boot must land where `bootslot` says: a fresh install in R, A's
//! first start, which commits it, more starts of A than a trial has tries, B
//! staged, B failing all three of its tries through R, A again, saying what
//! happened to B, R staying up once A has failed too, and A again after the
//! restart a person types there.

use super::{SlotB, TestCase, UpdateDisk, case};
use crate::blklog::Data;
use crate::disk::Fixture;

mod watchdog;
use watchdog::{HC_HANGS, HU_COMMITS, WD_COMMITS};

/// A `kai-data` disk for `fs`, so `updated` has `/system/trust` and
/// `/system/updates`; one per chained case, kept across its boots.
pub(super) const DATA: Data = Data {
    nvme: false,
    log: None,
    gpt: true,
};

/// A slot boot: ends in a reset, which QEMU reports as status 0 under `-no-reboot`.
pub(super) const fn boot(
    name: &'static str,
    cmdline: &'static str,
    expect: &'static [&'static str],
) -> TestCase {
    TestCase {
        expect,
        server: false,
        resets: true,
        slots: true,
        ..case(name, cmdline)
    }
}

const A_RESTARTED: TestCase = boot(
    "slot-ab (14: kai-a after the restart)",
    "test=slot panic=reset",
    &[
        "slots: booted kai-a (record read)",
        "slots: up in kai-a (committed, 0 tries left)",
        "slots: next boot kai-a",
    ],
);
/// The shipped system in R, with no `test=`: its desktop opens on the Kai pane
/// and the message, and `restart` typed there, allowed on the card (`y` twice),
/// starts the kept kai-a again.
const R_STAYS: TestCase = TestCase {
    then: Some(&A_RESTARTED),
    keys: &[
        &["~2000", "r", "e", "s", "t", "a", "r", "t", "ret"],
        &["~1000", "y", "y"],
    ],
    keys_on: &[
        "desktop: the Kai pane says this is recovery",
        " shows on the card",
    ],
    ..boot(
        "slot-ab (13: R stays up and a person restarts it)",
        "",
        &[
            "slots: booted recovery (record read)",
            "slots: nothing bootable; R stays up",
            "Kernel AI could not start your system, so this is recovery. Type restart to try again.",
            "slots: a restart asked for in recovery arms kai-a again (committed)",
        ],
    )
};
const A_AGAIN: TestCase = TestCase {
    then: Some(&R_STAYS),
    ..boot(
        "slot-ab (12: back on kai-a, which has one failure to spare)",
        "test=slot slot-do=last-chance panic=reset",
        &[
            // A slot boot holds updated's record calls until its lever has run.
            "slots: the record waits for this boot's lever",
            "slots: booted kai-a (record read)",
            "slots: up in kai-a (committed, 0 tries left)",
            "slots: the last boot of kai-b faulted (kind 1)",
            "slots: next boot recovery",
        ],
    )
};
const R_GIVES_UP_ON_B: TestCase = TestCase {
    then: Some(&A_AGAIN),
    ..boot(
        "slot-ab (11: R moves to kai-a)",
        "test=slot panic=reset",
        &[
            "slots: booted recovery (record read)",
            "slots: R arms kai-a (committed)",
        ],
    )
};
const B_FAILS_3: TestCase = TestCase {
    then: Some(&R_GIVES_UP_ON_B),
    ..boot(
        "slot-ab (10: kai-b fails a third time)",
        "test=slot slot-do=panic panic=reset",
        &[
            "slots: booted kai-b",
            "slots: fault recorded in kai-b; R boots next",
        ],
    )
};
const R_RETRIES_B_2: TestCase = TestCase {
    then: Some(&B_FAILS_3),
    ..boot(
        "slot-ab (9: R tries kai-b again)",
        "test=slot panic=reset",
        &["slots: R arms kai-b (trial)"],
    )
};
const B_FAILS_2: TestCase = TestCase {
    then: Some(&R_RETRIES_B_2),
    ..boot(
        "slot-ab (8: kai-b fails again)",
        "test=slot slot-do=panic panic=reset",
        &[
            "slots: booted kai-b",
            "slots: fault recorded in kai-b; R boots next",
        ],
    )
};
const R_RETRIES_B: TestCase = TestCase {
    then: Some(&B_FAILS_2),
    ..boot(
        "slot-ab (7: R tries kai-b again)",
        "test=slot panic=reset",
        &[
            "slots: booted recovery (record read)",
            "slots: R arms kai-b (trial)",
        ],
    )
};
const B_FAILS: TestCase = TestCase {
    then: Some(&R_RETRIES_B),
    ..boot(
        "slot-ab (6: kai-b fails before its checks)",
        "test=slot slot-do=panic panic=reset",
        &[
            "slots: booted kai-b (record read)",
            "slots: fault recorded in kai-b; R boots next",
        ],
    )
};
const A_STAGES_B: TestCase = TestCase {
    then: Some(&B_FAILS),
    ..boot(
        "slot-ab (5: kai-a stages kai-b)",
        "test=slot slot-do=stage slot-seq=2 panic=reset",
        &[
            "slots: up in kai-a (committed, 0 tries left)",
            "slots: staged kai-b as release 2; restarting into it",
            "slots: next boot kai-b",
        ],
    )
};
/// A short start of the committed kai-a: it spends no try.
const fn a_short(name: &'static str, then: &'static TestCase) -> TestCase {
    TestCase {
        then: Some(then),
        ..boot(
            name,
            "test=slot panic=reset",
            &[
                "slots: up in kai-a (committed, 0 tries left)",
                "slots: next boot kai-a",
            ],
        )
    }
}
const A_THIRD: TestCase = a_short("slot-ab (4: a third short start)", &A_STAGES_B);
const A_SECOND: TestCase = a_short("slot-ab (3: a second short start)", &A_THIRD);
/// A first install's first start commits it (`bootslot::commits_at_up`), with
/// no probation. Were it a trial, three short starts would spend its tries and
/// boot 5 would be R's.
const A_FIRST: TestCase = TestCase {
    then: Some(&A_SECOND),
    ..boot(
        "slot-ab (2: kai-a's first start commits it)",
        "test=slot panic=reset",
        &[
            "slots: booted kai-a (record read)",
            "slots: up in kai-a (trial, 2 tries left)",
            "slots: kai-a came up with no other release to go back to and is committed",
            "watchdog: disarmed",
            "slots: next boot kai-a",
        ],
    )
};

/// The first boot of a fresh slot disk: R installs and arms A.
pub(super) const INSTALL: &[&str] = &[
    "slots: booted recovery (record missing)",
    "slots: in R with no record: installed release 1 in kai-a and kai-b as trials",
    "slots: R arms kai-a (trial)",
    "slots: next boot kai-a",
];

/// R with no record rebuilds it from each slot's `boot/slot` (ADR 0008 §4,
/// bug hunt 7 H7-14): an installed disk's kai-b has none, so only kai-a,
/// at its own release, is a trial.
const REBUILD_B_CLEARED: TestCase = TestCase {
    slot_b: SlotB::Cleared,
    ..boot(
        "slot-rebuild-b-cleared",
        "test=slot panic=reset",
        &[
            "slots: booted recovery (record missing)",
            "slots: in R with no record: rebuilt from boot/slot: kai-a Some(1), kai-b None",
            "slots: R arms kai-a (trial)",
            "slots: next boot kai-a",
        ],
    )
};
/// The same with kai-b at a newer release than kai-a: the newer is armed. A
/// trial beside another release, so probation's cases start from it too.
const fn b_newer(name: &'static str, then: Option<&'static TestCase>) -> TestCase {
    TestCase {
        slot_b: SlotB::Release(2),
        then,
        ..boot(
            name,
            "test=slot panic=reset",
            &[
                "slots: booted recovery (record missing)",
                "slots: in R with no record: rebuilt from boot/slot: kai-a Some(1), kai-b Some(2)",
                "slots: R arms kai-b (trial)",
                "slots: next boot kai-b",
            ],
        )
    }
}

/// `update-stage` boot 3: B, written by `updated`, boots as its trial, beside
/// the committed A: from it R and A are not to be written.
const B_UP: TestCase = boot(
    "update-stage (3: kai-b boots its trial)",
    "test=update panic=reset",
    &[
        "slots: booted kai-b (record read)",
        "slots: up in kai-b (trial, 2 tries left)",
        "updated: SLOT_WRITE refuses the active slot",
        "updated: SLOT_WRITE refuses R from a trial slot",
        "updated: FAIL refused: B is a trial and A is committed; staging A would leave nothing to fall back to",
        "update: restarting into kai-b",
    ],
);
/// `update-stage` boot 2: `updated` in A checks the Update calls, the import
/// disk's among them, writes B and restarts into it. The import disk holds a
/// GGUF file and no disk is `kai-model`, so the kernel must not take it for
/// the model (P4 task 10).
const A_UPDATES: TestCase = TestCase {
    then: Some(&B_UP),
    import: Some(Fixture::Gguf),
    ..boot(
        "update-stage (2: updated stages kai-b)",
        "test=update panic=reset",
        &[
            "slots: up in kai-a (trial, 2 tries left)",
            "updated: slots R ",
            "this boot runs in A",
            "block: kai-import disk holds a GGUF file; a disk with a role is never the model",
            "updated: SLOT_WRITE refuses the active slot",
            "updated: the import disk reads, 4104 sectors of a GGUF file, and SLOT_WRITE refuses it",
            "updated: BOOTREC_SET refuses a bad record and arming a slot being written",
            "updated: staged B as release 2: ",
            "update: restarting into kai-b",
        ],
    )
};

/// `update-disk` boot 5: committed B finds `pending` and clears it, with no
/// restore, and the same disk offered again is no newer release.
const B_HELD: TestCase = TestCase {
    data: Some(DATA),
    update: Some(UpdateDisk::ROOT1),
    ..boot(
        "update-disk (5: the update held)",
        "test=update updated=update panic=reset",
        &[
            "slots: booted kai-b (record read)",
            "updated: release 2 in B committed; the update held",
            "updated: update snapshot ",
            " is dropped",
            "updated: reconciled: Held",
            "updated: FAIL refused: release 2 is not newer than 2 (anti-rollback)",
            "updated: restarting into the running slot",
        ],
    )
};
/// `update-disk` boot 4: B again, its try spent on boot 3, and it commits.
const B_AGAIN: TestCase = TestCase {
    then: Some(&B_HELD),
    data: Some(DATA),
    keeps_slot_b: true,
    ..boot(
        "update-disk (4: kai-b commits)",
        "test=slot slot-do=commit panic=reset",
        &[
            "slots: up in kai-b (trial, 1 tries left)",
            "slots: committed kai-b",
        ],
    )
};
/// The console, then `update` and Enter, at a boot with no `test=` mode.
const TO_CONSOLE: &[&str] = &["~1000", "ctrl-alt-f12"];
const UPDATE: &[&str] = &["~2000", "u", "p", "d", "a", "t", "e", "ret"];
const CONSOLE_UP: &str = "desktop: lost the screen to the console";
/// `update-disk` boot 3: the bytes `updated` wrote start (kai-b is kept), on
/// trial, with the log boot 2 saved. No update is taken before B commits.
const B_FROM_DISK: TestCase = TestCase {
    then: Some(&B_AGAIN),
    data: Some(DATA),
    update: Some(UpdateDisk::ROOT1),
    keeps_slot_b: true,
    keys: &[TO_CONSOLE, UPDATE, &["~2000", "l", "o", "g", "ret"]],
    keys_on: &["slots: up in kai-b", CONSOLE_UP, "still being checked"],
    stops: true,
    ..boot(
        "update-disk (3: kai-b boots release 2)",
        "",
        &[
            "slots: booted kai-b (record read)",
            "slots: up in kai-b (trial, 2 tries left)",
            "updated: reconciled: OnTrial",
            "This release is still being checked.",
            "#2 update: ran",
        ],
    )
};
/// `update-disk` boot 2: a person types `update`. A Deny writes nothing, so the
/// second one asks again; its Allow writes B from the disk and restarts.
const A_FROM_DISK: TestCase = TestCase {
    then: Some(&B_FROM_DISK),
    data: Some(DATA),
    update: Some(UpdateDisk::ROOT1),
    keys: &[TO_CONSOLE, UPDATE, &["~1000", "n"], UPDATE, &["~1000", "y"]],
    keys_on: &["up in kai-a", CONSOLE_UP, "1 Allow", "declined", "1 Allow"],
    ..boot(
        "update-disk (2: the person's update writes kai-b)",
        "",
        &[
            "Install release 2 and restart",
            "updated: the trusted root is the slot's own",
            "updated: the update disk's repository verifies: slot.img is release 2, ",
            "updated: wrote release 2 into B and checked its sha256",
            "updated: the verified metadata is in /system/trust",
            "updated: took update snapshot ",
            "request 2: restarting",
        ],
    )
};
/// `update-tampered` boot 4: the firmware's variables lost, kai-b holds no release.
const R_AFTER_REFUSAL: TestCase = TestCase {
    name: "update-tampered (4: recovery arms kai-a)",
    slot_b: SlotB::Same,
    keeps_slot_b: true,
    fresh_vars: true,
    ..REBUILD_B_CLEARED
};
/// `update-tampered` boot 3: A again, and B, refused, cannot boot.
const A_AFTER_REFUSAL: TestCase = boot(
    "update-tampered (3: still kai-a)",
    "test=slot panic=reset",
    &[
        "slots: booted kai-a (record read)",
        "slots: up in kai-a (committed, 0 tries left)",
        "slots: kai-b cannot boot (Updating)",
    ],
);
/// `update-tampered` boot 2: the image on the disk is not the one signed.
const A_REFUSES: TestCase = TestCase {
    then: Some(&TestCase {
        then: Some(&R_AFTER_REFUSAL),
        keeps_slot_b: true,
        ..A_AFTER_REFUSAL
    }),
    update: Some(UpdateDisk::TAMPERED),
    ..boot(
        "update-tampered (2: updated refuses the image)",
        "test=update updated=update panic=reset",
        &[
            "updated: the update disk's repository verifies: slot.img is release 2, ",
            "updated: FAIL refused: slot.img does not match its signed sha256; B stays unbootable",
            "updated: restarting into the running slot",
        ],
    )
};

/// After probation: the next boot of B finds it committed, and the floor its
/// release set retired A.
const B_COMMITTED: TestCase = boot(
    "slot-probation (3: kai-b committed)",
    "test=slot panic=reset",
    &[
        "slots: up in kai-b (committed, 0 tries left)",
        "slots: kai-a cannot boot (Unbootable)",
    ],
);
/// Probation's busy rule: 6 shell requests and 3 s, then a last check.
const B_PROBATION: TestCase = TestCase {
    then: Some(&B_COMMITTED),
    resets: false,
    ..boot(
        "slot-probation (2: kai-b on probation)",
        "test=probation probation_calls=5 probation_ms=3000 probation-lines=6 panic=reset",
        &[
            "slots: up in kai-b (trial, 2 tries left)",
            "probation: sent the shell 6 requests",
            "slots: kai-b passed probation (",
            "probation: kai-b is committed",
        ],
    )
};
/// Probation's idle rule: no requests, so 4 times `probation_ms` and 2 checks.
/// The trial runs about 24 s against a 10 s watchdog, so the petting is what
/// keeps it up (#1571's review): a watchdog reset fails the boot. 10 s, not
/// 5, rides out a few seconds' vCPU stall (#1632's review).
const B_IDLE: TestCase = TestCase {
    resets: false,
    ..boot(
        "slot-idle (2: an idle kai-b commits, petted past a 10 s watchdog)",
        "test=probation probation_calls=1000 probation_ms=6000 watchdog_s=10 panic=reset",
        &[
            "watchdog: armed for 10 s",
            "probation: sent the shell 0 requests",
            "slots: kai-b passed probation (0 requests, ",
            "watchdog: disarmed",
            "probation: kai-b is committed",
        ],
    )
};

/// `slot-rebase` boot 3: the commit a stale set would have dropped is there.
const REBASE_KEPT: TestCase = boot(
    "slot-rebase (3: kai-b committed)",
    "test=slot panic=reset",
    &["slots: up in kai-b (committed, 0 tries left)"],
);
/// `slot-rebase` boot 2 (#1567's review): `updated` reads the record while
/// kai-b is a trial and sets it only after probation commits it, so
/// BOOTREC_SET answers Busy and `updated`'s `set` rebases onto the commit.
/// `probation_ms=15000` puts the idle commit about 60 s in, well after the
/// read and inside `updated`'s 120 s wait.
const REBASE_SETS: TestCase = TestCase {
    then: Some(&REBASE_KEPT),
    ..boot(
        "slot-rebase (2: a set from before the commit is rebased)",
        "test=update updated=rebase probation_calls=1000 probation_ms=15000 panic=reset",
        &[
            "slots: up in kai-b (trial, 2 tries left)",
            "updated: rebase: read the record while B is a trial",
            "slots: kai-b passed probation (0 requests, ",
            "updated: rebase: B is committed; setting the record read before",
            "updated: B committed meanwhile; setting the record again with it",
            "updated: rebase: B's commit stayed",
            "updated: restarting into the running slot",
        ],
    )
};

/// `slot-efi-fault` boot 3: R finds kai-a's boot lost, not faulted, and arms
/// it again with a try spent.
const R_AFTER_EFI_FAULT: TestCase = boot(
    "slot-efi-fault (3: R arms kai-a again)",
    "test=slot panic=reset",
    &[
        "slots: booted recovery (record read)",
        "slots: R arms kai-a (trial)",
        "slots: next boot kai-a",
    ],
);
/// `slot-efi-fault` boot 2 (bug hunt 4, H4-11): kai-a faults inside a firmware
/// call. The firmware is not entered again, so the fault is not recorded and
/// the reset is the FADT's; before, the fault path spun on efi's lock.
const A_EFI_FAULT: TestCase = TestCase {
    then: Some(&R_AFTER_EFI_FAULT),
    ..boot(
        "slot-efi-fault (2: kai-a faults inside a firmware call)",
        "test=slot slot-do=efi-fault panic=reset",
        &[
            "slots: booted kai-a (record read)",
            "fault: unexpected CPU exception; resetting the machine",
            "slots: a fault inside a firmware call; not recorded in kai-a",
            "power: rebooting through the FADT reset register",
        ],
    )
};

/// A rollback boot of `update-rollback`: slot-disk, on the case's data disk.
const fn rb(
    name: &'static str,
    cmdline: &'static str,
    expect: &'static [&'static str],
    then: Option<&'static TestCase>,
) -> TestCase {
    TestCase {
        then,
        data: Some(DATA),
        ..boot(name, cmdline, expect)
    }
}

/// `update-rollback` boot 10: A, back after B failed all its tries, restores
/// `system` from the snapshot taken before B's first boot.
const RB_RESTORE: TestCase = rb(
    "update-rollback (10: kai-a restores system)",
    "test=update updated=reconcile panic=reset",
    &[
        "slots: booted kai-a (record read)",
        "slots: kai-b cannot boot (Unbootable)",
        "updated: release 2 in B failed before it committed; restored the system volume from update snapshot ",
        "updated: pending is gone after the restore",
        "updated: update snapshot ",
        " is dropped",
        "updated: reconciled: Restored",
    ],
    None,
);
const RB_R3: TestCase = rb(
    "update-rollback (9: R moves to kai-a)",
    "test=slot panic=reset",
    &["slots: R arms kai-a (committed)"],
    Some(&RB_RESTORE),
);
const RB_B3: TestCase = rb(
    "update-rollback (8: kai-b fails a third time)",
    "test=slot slot-do=panic panic=reset",
    &["slots: fault recorded in kai-b; R boots next"],
    Some(&RB_R3),
);
const RB_R2: TestCase = rb(
    "update-rollback (7: R tries kai-b again)",
    "test=slot panic=reset",
    &["slots: R arms kai-b (trial)"],
    Some(&RB_B3),
);
const RB_B2: TestCase = rb(
    "update-rollback (6: kai-b fails again)",
    "test=slot slot-do=panic panic=reset",
    &["slots: fault recorded in kai-b; R boots next"],
    Some(&RB_R2),
);
const RB_R1: TestCase = rb(
    "update-rollback (5: R tries kai-b again)",
    "test=slot panic=reset",
    &["slots: R arms kai-b (trial)"],
    Some(&RB_B2),
);
const RB_B1: TestCase = rb(
    "update-rollback (4: kai-b, release 2, fails before its checks)",
    "test=slot slot-do=panic panic=reset",
    &[
        "slots: booted kai-b (record read)",
        "slots: fault recorded in kai-b; R boots next",
    ],
    Some(&RB_R1),
);
/// `update-rollback` boot 3: committed A takes release 2 from the update disk
/// into B, with the snapshot and `pending` recorded first.
const RB_UPDATE: TestCase = TestCase {
    update: Some(UpdateDisk::ROOT1),
    ..rb(
        "update-rollback (3: kai-a writes kai-b from the disk)",
        "test=update updated=update panic=reset",
        &[
            "updated: wrote release 2 into B and checked its sha256",
            "updated: took update snapshot ",
            "update: restarting into kai-b",
        ],
        Some(&RB_B1),
    )
};
const RB_COMMIT: TestCase = rb(
    "update-rollback (2: kai-a commits)",
    "test=slot slot-do=commit panic=reset",
    &["slots: committed kai-a"],
    Some(&RB_UPDATE),
);

/// `update-window` boot 3: the restart in the window boots B.
const W_B: TestCase = TestCase {
    data: Some(DATA),
    ..boot(
        "update-window (3: kai-b boots)",
        "test=slot panic=reset",
        &["slots: booted kai-b (record read)"],
    )
};
/// `update-window` boot 2: `updated` stages B without restarting, reads
/// `/system/state/restart` through its read-only `dir=restart`, then restarts into
/// B inside the restart window (`window=now`, from the current minute) after
/// a heads-up.
const W_STAGE: TestCase = TestCase {
    then: Some(&W_B),
    data: Some(DATA),
    update: Some(UpdateDisk::ROOT1),
    ..boot(
        "update-window (2: updated waits for the restart window)",
        "test=update updated=update updated.restart=window updated.window=now updated.heads_up_s=2 panic=reset",
        &[
            "updated: wrote release 2 into B and checked its sha256",
            "updated: took update snapshot ",
            "updated: no restart window is saved",
            "updated: release 2 is staged in B; the restart window is ",
            "updated: restarting into B in 2 s, inside the restart window",
            "updated: restarting into B in the restart window",
            "update: restarting into kai-b",
        ],
    )
};

/// `model-import` boot 2: the store's hint names the fixture, which the kernel
/// maps from the store and `llm` cannot run, so its trial rolls back.
const M_TRIAL: TestCase = TestCase {
    expect: &[
        "model: 2101245 bytes reserved for the model store's model; fs fills them",
        "updated: model 73174ba39c9a is on trial",
        "updated: model 73174ba39c9a rolled back: it did not load: ",
    ],
    server: false,
    data: Some(DATA),
    // The imported fixture is now the store's model: the boot reserves its
    // runs only with the memory a case with that store gets (`store:`).
    memory_mib: Some(super::with_case_room(crate::disk::memory_mib_for(
        crate::disk::GGUF_LEN as u64,
    ))),
    ..case(
        "model-import (2: the fixture's trial rolls back)",
        "test=update updated=probation",
    )
};

pub(super) const CASES: &[TestCase] = &[
    // Spikes S08-3 and S11-1: P-256 and Ed25519 verification, a 1,000-target
    // `packages` role and SHA-256 in soft-float ring 3, reported in the log.
    TestCase {
        expect: &["tuf-bench: done"],
        server: false,
        ..case("tuf-bench", "test=tuf-bench")
    },
    TestCase {
        then: Some(&A_FIRST),
        ..boot("slot-ab", "test=slot panic=reset", INSTALL)
    },
    // A trial that hangs with interrupts off (ADR 0008 §5): the hardware
    // watchdog resets it, and R counts each lost boot as a failed try.
    TestCase {
        then: Some(&WD_COMMITS),
        ..boot("watchdog-hang", "test=slot panic=reset", INSTALL)
    },
    // The same on CPU 1 alone, and after *up* on probation (#1571's review).
    TestCase {
        then: Some(&HC_HANGS),
        ..boot("watchdog-hang-cpu1", "test=slot panic=reset", INSTALL)
    },
    TestCase {
        then: Some(&HU_COMMITS),
        ..boot("watchdog-hang-up", "test=slot panic=reset", INSTALL)
    },
    // The Update kind (ADR 0008 §10): `updated` alone reaches the slots and the
    // boot record, and stages the slot that is not running.
    TestCase {
        then: Some(&A_UPDATES),
        ..boot("update-stage", "test=slot panic=reset", INSTALL)
    },
    // Probation (ADR 0008 §5): a trial slot commits after its requests and
    // time with no fault, or, idle, after 4 times the time and 2 checks.
    b_newer("slot-probation", Some(&B_PROBATION)),
    b_newer("slot-idle", Some(&B_IDLE)),
    // A set from a record read before probation's commit: Busy, then rebased
    // onto the commit, which the next boot still finds.
    b_newer("slot-rebase", Some(&REBASE_SETS)),
    // A fault inside a firmware call still resets, and R boots next.
    TestCase {
        then: Some(&A_EFI_FAULT),
        ..boot("slot-efi-fault", "test=slot panic=reset", INSTALL)
    },
    // An update from the update disk (ADR 0008 §12), checked by kaituf against
    // the slot's root, and the same disk with the image tampered after signing.
    TestCase {
        then: Some(&A_FROM_DISK),
        data: Some(DATA),
        ..boot("update-disk", "test=slot panic=reset", INSTALL)
    },
    // The model channel (P4 task 10): the import disk's fixture, a target of the
    // signed `models` role, is imported into the store and used from the next
    // restart; that boot judges its trial.
    TestCase {
        then: Some(&M_TRIAL),
        data: Some(DATA),
        import: Some(Fixture::Gguf),
        expect: &[
            "block: kai-import disk holds a GGUF file; a disk with a role is never the model",
            "updated: models: 6 signed, 0 stored",
            "updated: ok importing fixture 2101245",
            "updated: imported fixture (73174ba39c9a), 2101245 bytes",
            "updated: model_use fixture: the next restart uses it, on trial",
            // Off a slot image there is no lever, so no wait for one.
            "updated: the boot record answered at once",
        ],
        server: false,
        ..case("model-import", "test=update updated=models")
    },
    // The restart window (P4 question 10): staged, then a restart only inside it.
    TestCase {
        then: Some(&W_STAGE),
        data: Some(DATA),
        ..boot("update-window", "test=slot panic=reset", INSTALL)
    },
    TestCase {
        then: Some(&A_REFUSES),
        ..boot("update-tampered", "test=slot panic=reset", INSTALL)
    },
    // The way back (ADR 0008 §10): a new slot that fails before it commits
    // leaves the old slot to restore `system` from the update snapshot.
    rb(
        "update-rollback",
        "test=slot panic=reset",
        INSTALL,
        Some(&RB_COMMIT),
    ),
    REBUILD_B_CLEARED,
    b_newer("slot-rebuild-b-newer", None),
];
