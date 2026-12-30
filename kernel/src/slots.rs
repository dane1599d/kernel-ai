//! The boot lever (ADR 0008 section 4): on a slot image, each boot reads
//! `KaiBootState`, decides with `bootslot`, and writes the record and Limine's
//! `LoaderEntryOneShot` through `efi.rs`.
//!
//! - In R: what `bootslot::r_boots` arms, after a fault or a lost boot; with no
//!   record, `bootslot::rebuild` from kai-a's and kai-b's `boot/slot`.
//! - In A or B: once the required checks pass (the supervisor running and the
//!   shell serving), *up*; a first install commits there, any other trial after
//!   probation. A fault from then on goes through [`on_fault`], which records it
//!   and deletes the one-shot, so R boots next.
//!
//! A boot is on a slot image when its entry's command line names `slot=`
//! (`r`, `a` or `b`): Limine 12 reports partition 0 for a file loaded through
//! `boot(N):`, so the file's own partition cannot tell (decisions.md, S08-1).
//! The dev loop's directory ESP names no slot, and nothing here runs.
//!
//! `test=slot` drives the lever from the command line for the `slot-ab` case:
//! `slot-do=commit`, `slot-do=stage` (the other slot, as `slot-seq=`),
//! `slot-do=panic` (before the checks) and `slot-do=efi-fault` (a fault inside
//! a firmware call, before the checks), each ending the boot in a reset;
//! `slot-do=wait`, which stays up twice the watchdog's time before its reset;
//! and the hangs only the watchdog ends, interrupts off for good:
//! `slot-do=hang` (on the lever's CPU, before the checks), `slot-do=hang-cpu1`
//! (on CPU 1, before the checks, so CPU 0 still ticks) and `slot-do=hang-up`
//! (after *up*, before probation starts).
//!
//! A boot of A or B runs with the hardware watchdog armed
//! ([`crate::watchdog`]) from the PCI bind. Once the lever has read the record
//! it stays armed for a trial, until probation commits it, and is disarmed
//! for a committed slot, no record or one that does not decode or fit. Any
//! other failed read leaves it armed, petted, for the whole boot.

use crate::efi::{self, Guid, KAI, NV_BS_RT};
use crate::{bootfiles, ipc, log, slot_volume, threads};
use bootslot::glue::SetFailed;
use bootslot::{ArmFailed, InR, Nv, Reason, Record, Refused, Slot, UpFailed};
use core::sync::atomic::{AtomicBool, Ordering};
use spin::Mutex;

/// The Boot Loader Interface's vendor GUID, which Limine reads its variables under.
const BLI: Guid = Guid {
    data1: 0x4a67_b082,
    data2: 0x0a4c,
    data3: 0x41cf,
    data4: [0xb6, 0xc7, 0x44, 0x0b, 0x29, 0xbb, 0x8c, 0x4f],
};
const RECORD: &str = "KaiBootState";
const ONE_SHOT: &str = "LoaderEntryOneShot";
/// The bundle entry holding the slot's `kai-slot 1`.
const SLOT_FILE: &str = "kai.slot";
/// How long the required checks may take before the boot counts as failed.
const CHECKS_MS: u64 = 60_000;
/// `last_fault.kind` values.
const FAULT_PANIC: u8 = 1;

/// The record as this boot found it and the slot it runs in, once read: what the
/// fault path writes from.
static BOOTED: Mutex<Option<(Nv, Slot)>> = Mutex::new(None);
/// Held across BOOTREC_SET's read of the record and its writes (the record,
/// then the one-shot), and across probation's commit from the record it reads,
/// so POWER_REBOOT's reset ([`reset_when_set`]) never lands between the writes
/// and each change is made to the record as the firmware holds it.
static SETTING: Mutex<()> = Mutex::new(());

/// The BLI entry id of a slot, as `limine.conf` names it.
pub fn entry_id(slot: Slot) -> &'static str {
    match slot {
        Slot::R => "recovery",
        Slot::A => "kai-a",
        Slot::B => "kai-b",
    }
}

/// The value of `key=` on the command line.
fn word(key: &str) -> Option<&'static str> {
    crate::cmdline()
        .split_whitespace()
        .find_map(|word| word.strip_prefix(key)?.strip_prefix('='))
}

/// The slot this kernel was loaded from, or `None` off a slot image.
pub fn this_slot() -> Option<Slot> {
    match word("slot")? {
        "r" => Some(Slot::R),
        "a" => Some(Slot::A),
        "b" => Some(Slot::B),
        _ => None,
    }
}

/// `KaiBootState`, or `None` when the firmware has none (a fresh install, or
/// NVRAM cleared: R installs). A record that is there but does not decode (a
/// bad CRC, a bad field, or a newer VERSION) is an error, not a missing one:
/// R stays up and writes nothing (ADR 0008), so the floors and the commits it
/// held are never rebuilt from nothing, and a system slot boots without the
/// lever and commits nothing.
fn read_record() -> Result<Option<Record>, Unread> {
    let mut bytes = [0u8; 128];
    let found = match efi::get_variable(&KAI, RECORD, &mut bytes) {
        Ok(len) => Some(&bytes[..len]),
        Err(efi::Error::NotFound) => None,
        // A record over 128 bytes never fits, so it is as good as undecodable.
        Err(efi::Error::BufferTooSmall(_)) => return Err(Unread::Undecodable),
        Err(_) => return Err(Unread::Firmware),
    };
    bootslot::read(found).map_err(|bootslot::Undecodable| Unread::Undecodable)
}

/// Why [`read_record`] has no record to give.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Unread {
    /// GetVariable failed, other than for a record too large to read.
    Firmware,
    /// The bytes are there and do not decode, or are over 128 bytes.
    Undecodable,
}

impl Unread {
    fn message(self) -> &'static str {
        match self {
            Unread::Firmware => "slots: cannot read KaiBootState",
            Unread::Undecodable => {
                "slots: KaiBootState does not decode (a bad CRC or a newer version); R stays up"
            }
        }
    }
}

/// Writes what `after` changed from `before`: the record, then the one-shot.
fn write(before: &Nv, after: &Nv) -> Result<(), efi::Error> {
    write_record(before, after)?;
    if after.one_shot == before.one_shot {
        return Ok(());
    }
    write_one_shot(after.one_shot)
}

/// R's arm, in [`bootslot::arm_writes`]'s order: the one-shot first only to
/// re-arm the slot it found armed (a cut between the writes spares its try),
/// the record stored even when the one-shot fails, and the one-shot deleted
/// again when the record fails after it.
fn write_arm(before: &Nv, after: &Nv, next: Slot) -> Result<(), ArmFailed<efi::Error>> {
    bootslot::arm_writes(before.record.armed, next, write_one_shot, || {
        write_record(before, after)
    })
}

/// Writes `after`'s record if it changed from `before`'s.
fn write_record(before: &Nv, after: &Nv) -> Result<(), efi::Error> {
    if before.record == after.record {
        return Ok(());
    }
    let mut record = after.record;
    record.boot_seq = before.record.boot_seq.wrapping_add(1);
    efi::set_variable(&KAI, RECORD, NV_BS_RT, &record.encode())
}

/// Sets Limine's one-shot to `slot`'s entry, or deletes it.
fn write_one_shot(one_shot: Option<Slot>) -> Result<(), efi::Error> {
    let result = match one_shot {
        Some(slot) => {
            let mut bytes = [0u8; 64];
            let mut n = 0;
            for byte in entry_id(slot).bytes().chain(core::iter::once(0)) {
                bytes[n] = byte;
                n += 2;
            }
            efi::set_variable(&BLI, ONE_SHOT, NV_BS_RT, &bytes[..n])
        }
        None => efi::set_variable(&BLI, ONE_SHOT, NV_BS_RT, &[]),
    };
    match result {
        Err(efi::Error::NotFound) if one_shot.is_none() => Ok(()),
        other => other,
    }
}

/// Resets, once `after` is `written`, into the slot it arms (or R without a
/// one-shot).
fn finish(after: &Nv, written: Result<(), efi::Error>) -> ! {
    if let Err(error) = written {
        log!("slots: SetVariable failed: {error:?}");
    }
    log!(
        "slots: next boot {}",
        entry_id(after.one_shot.unwrap_or(Slot::R))
    );
    efi::reset()
}

/// A hang has logged its line.
static HUNG: AtomicBool = AtomicBool::new(false);

/// The hangs' end: interrupts off on this CPU for good.
fn hang() -> ! {
    log!(
        "slots: slot-do=hang: interrupts off on CPU {} for good",
        crate::percpu::index()
    );
    HUNG.store(true, Ordering::Release);
    loop {
        x86_64::instructions::interrupts::disable();
        x86_64::instructions::hlt();
    }
}

fn describe(record: &Record, slot: Slot) -> &'static str {
    let state = record.slot(slot);
    match (state.successful, state.tries) {
        (true, _) => "committed",
        (false, 0) => "trial, no tries left",
        (false, _) => "trial",
    }
}

/// This slot's release, from the `kai-slot 1` in its bundle.
fn own_release() -> Option<(u32, u32)> {
    let text = core::str::from_utf8(bootfiles::find(SLOT_FILE)?).ok()?;
    let file = bootslot::slotfile::parse(text)?;
    Some((file.release_seq, file.epoch))
}

/// What a boot in a slot asked for on its command line, in `test=slot`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Restart,
    Commit,
    Stage(u32),
    Panic,
    EfiFault,
    Hang,
    HangCpu1,
    HangUp,
    Wait,
}

fn action() -> Action {
    let seq = word("slot-seq").and_then(|s| s.parse().ok()).unwrap_or(2);
    match word("slot-do") {
        Some("commit") => Action::Commit,
        Some("stage") => Action::Stage(seq),
        Some("panic") => Action::Panic,
        Some("efi-fault") => Action::EfiFault,
        Some("hang") => Action::Hang,
        Some("hang-cpu1") => Action::HangCpu1,
        Some("hang-up") => Action::HangUp,
        Some("wait") => Action::Wait,
        _ => Action::Restart,
    }
}

/// The boot lever, after user space has started. Returns only when the boot is
/// off a slot image, or R stays up, or a slot boot is up and stays running
/// outside `test=slot`.
pub fn on_boot(test: bool) {
    lever(test);
    LEVER_DONE.store(true, Ordering::SeqCst);
}

/// Whether this boot's lever has written its record: until then `updated`'s
/// BOOTREC_* and SLOT_WRITE calls answer Busy, so the lever's write never
/// overwrites a change of theirs. A boot off a slot image has no lever write
/// ([`lever`] returns before it reads the record), so there is nothing to wait
/// for: a test boot that never runs the lever does not hold `updated` for
/// its whole wait.
pub fn lever_done() -> bool {
    LEVER_DONE.load(Ordering::SeqCst) || this_slot().is_none()
}

static LEVER_DONE: AtomicBool = AtomicBool::new(false);
/// This boot committed its slot (and logged it).
static COMMITTED: AtomicBool = AtomicBool::new(false);
/// *Up*'s record write failed: the firmware still holds the try this boot
/// spent, so [`set`] never arms this slot again while it is a trial.
static UP_LOST: AtomicBool = AtomicBool::new(false);

fn lever(test: bool) {
    let Some(slot) = this_slot() else {
        return;
    };
    let record = match read_record() {
        Ok(record) => record,
        Err(unread) => {
            log!("{}; booting without the lever", unread.message());
            // A record that does not decode (or fit) never will, and R stays
            // up on it. Any other failed read stays armed for the whole boot,
            // petted, so a trial that hangs still resets (#1632's review).
            if unread == Unread::Undecodable {
                crate::watchdog::disarm();
            }
            return;
        }
    };
    let before = Nv {
        record: record.unwrap_or_default(),
        one_shot: None,
    };
    let mut nv = before;
    log!(
        "slots: booted {} (record {})",
        entry_id(slot),
        if record.is_some() { "read" } else { "missing" }
    );
    match bootslot::start(slot, record) {
        bootslot::Start::RBoots(_) | bootslot::Start::Install => {
            return in_r(record.is_some(), before, nv);
        }
        // *Up* on no record would write one with no floors, armed nowhere: R,
        // booting next with none, installs instead.
        bootslot::Start::NoRecord => {
            log!(
                "slots: no record in {}; booting without the lever",
                entry_id(slot)
            );
            crate::watchdog::disarm();
            return;
        }
        bootslot::Start::Slot(_) => {}
    }
    *BOOTED.lock() = Some((before, slot));
    // A trial that hangs with interrupts off resets, and R counts the lost
    // boot (ADR 0008 §5). The bind armed it already; a committed slot needs
    // none.
    if before.record.slot(slot).successful {
        crate::watchdog::disarm();
    } else if !crate::watchdog::armed() && !crate::watchdog::arm(crate::watchdog::trial_s()) {
        log!("slots: no hardware watchdog for this trial");
    }
    let action = if test { action() } else { Action::Restart };
    if action == Action::Hang {
        hang();
    }
    if action == Action::HangCpu1 {
        // Only CPU 1 stops: CPU 0's tick, which pets, goes on, as the line
        // after a second shows, so only the rule that every online CPU ticks
        // resets this boot.
        let pinned = threads::pin_current(Some(0))
            .and_then(|()| threads::spawn_pinned(1, "hang", |_| hang(), 0));
        if let Err(why) = pinned {
            crate::fail(&alloc::format!("slots: slot-do=hang-cpu1: {why}"));
        }
        while !HUNG.load(Ordering::Acquire) {
            threads::sleep_ms(10);
        }
        // Past the first pet the every-CPU rule refuses, 1 to 2 s after the
        // hang, and still over 2 s before the reset (#1648's review).
        threads::sleep_ms(2_500);
        log!(
            "slots: slot-do=hang-cpu1: CPU {} still ticks 2.5 s after CPU 1 stopped",
            crate::percpu::index()
        );
        loop {
            threads::sleep_ms(60_000);
        }
    }
    if action == Action::Panic {
        panic!("slots: slot-do=panic before the required checks");
    }
    if action == Action::EfiFault {
        efi::fault_in_call();
    }
    if !checks_pass() {
        crate::fail("slots: the required checks did not pass");
    }
    bootslot::up(&mut nv, slot);
    log!(
        "slots: up in {} ({}, {} tries left)",
        entry_id(slot),
        describe(&nv.record, slot),
        nv.record.slot(slot).tries
    );
    if let Some(other) = slot.other()
        && nv.record.slot(other).reason != Reason::None
    {
        log!(
            "slots: {} cannot boot ({:?})",
            entry_id(other),
            nv.record.slot(other).reason
        );
    }
    if nv.record.last_fault.kind != 0 {
        log!(
            "slots: the last boot of {} faulted (kind {})",
            entry_id(Slot::ALL[usize::from(nv.record.last_fault.slot).min(2)]),
            nv.record.last_fault.kind
        );
    }
    match action {
        Action::Commit => {
            let epoch = own_release().map_or(0, |(_, epoch)| epoch);
            bootslot::commit(&mut nv, slot, epoch);
            log!("slots: committed {}", entry_id(slot));
        }
        Action::Stage(release_seq) => {
            let Some(other) = slot.other() else {
                crate::fail("slots: R has no other slot");
            };
            bootslot::stage_begin(&mut nv, other);
            bootslot::stage_end(&mut nv, other, release_seq);
            bootslot::restart_into(&mut nv, other);
            log!(
                "slots: staged {} as release {release_seq}; restarting into it",
                entry_id(other)
            );
        }
        Action::Restart
        | Action::Panic
        | Action::EfiFault
        | Action::Hang
        | Action::HangCpu1
        | Action::HangUp
        | Action::Wait => {}
    }
    // In [`bootslot::up_writes`]'s order: the fault path is told *up*'s
    // record before it is written, as BOOTREC_SET tells it, so a fault after
    // the write never puts the record before back (that would give the try
    // back to a trial whose one-shot is still set). A lost record is kept in
    // UP_LOST, so this boot never arms its slot again as a trial.
    let written = bootslot::glue::up_step(
        bootslot::up_writes,
        || *BOOTED.lock() = Some((nv, slot)),
        || write_record(&before, &nv),
        || {
            if nv.one_shot == before.one_shot {
                return Ok(());
            }
            write_one_shot(nv.one_shot)
        },
        || UP_LOST.store(true, Ordering::SeqCst),
    );
    let written = written.map_err(|(UpFailed::Record(error) | UpFailed::OneShot(error))| error);
    if action == Action::HangUp {
        // While tries are left, the one-shot names this slot again: the
        // watchdog's reset boots it, and that boot's *up* spends the next
        // try. After the last, R boots next.
        if let Err(error) = written {
            log!("slots: SetVariable failed: {error:?}");
        }
        hang();
    }
    if action == Action::Wait {
        // Up past twice the watchdog's time: a disarm that left the device
        // counting would reset this boot first (#1632's review).
        let seconds = 2 * u64::from(crate::watchdog::trial_s()) + 2;
        threads::sleep_ms(seconds * 1000);
        log!("slots: slot-do=wait: up {seconds} s past the lever, with no reset");
    }
    // On a first install probation has no older release to go back to.
    if bootslot::commits_at_up(&nv.record, slot) {
        commit(slot, "came up with no other release to go back to");
    }
    if test {
        finish(&nv, written);
    }
    // A normal boot keeps running.
    if let Err(error) = written {
        log!("slots: SetVariable failed: {error:?}");
    }
    let trial = !nv.record.slot(slot).successful && !COMMITTED.load(Ordering::SeqCst);
    // A trial slot runs on probation until it commits (ADR 0008 §5).
    if trial && let Err(why) = threads::spawn("probation", probation, slot as usize) {
        log!(
            "slots: no probation thread ({why}); {} stays a trial",
            entry_id(slot)
        );
    }
}

/// ADR 0008 §5's probation: `calls` requests served by the shell and `ms` with
/// no fault, then a last check; an idle machine commits after 4 times `ms` and 2
/// passing checks. A fault takes the fault path, which never commits.
struct Probation {
    calls: u64,
    ms: u64,
}

impl Probation {
    /// The ADR's figures, or `probation_calls=` and `probation_ms=` for tests:
    /// an installed system's command line names only its slot.
    fn from_cmdline() -> Probation {
        let number = |key, default| word(key).and_then(|v| v.parse().ok()).unwrap_or(default);
        Probation {
            calls: number("probation_calls", PROBATION_CALLS),
            ms: number("probation_ms", PROBATION_MS),
        }
    }
}

/// ADR 0008 §5: 20 requests and 10 minutes.
const PROBATION_CALLS: u64 = 20;
const PROBATION_MS: u64 = 600_000;
/// How often probation looks.
const PROBATION_TICK_MS: u64 = 1_000;

fn served() -> u64 {
    let (kernel, processes) = ipc::replies("shell");
    kernel + processes
}

fn probation(raw: usize) {
    let Some(slot) = Slot::ALL.get(raw).copied() else {
        return;
    };
    let rules = Probation::from_cmdline();
    let start = crate::hpet::nanos() / 1_000_000;
    let first = served();
    let mut idle_checks = 0;
    loop {
        threads::sleep_ms(PROBATION_TICK_MS);
        let elapsed = crate::hpet::nanos() / 1_000_000 - start;
        let calls = served().saturating_sub(first);
        let busy = calls >= rules.calls && elapsed >= rules.ms;
        // The idle rule: a check at 2 and at 4 times `ms`.
        if calls < rules.calls && elapsed >= 2 * rules.ms * (idle_checks + 1) && idle_checks < 2 {
            if !checks_pass() {
                crate::fail("slots: a required check failed on probation");
            }
            idle_checks += 1;
        }
        if busy || idle_checks == 2 {
            if !checks_pass() {
                crate::fail("slots: the last check before commit failed");
            }
            let s = elapsed / 1000;
            let why = alloc::format!("passed probation ({calls} requests, {s} s)");
            return commit(slot, &why);
        }
    }
}

/// *commit*: from the record as the firmware holds it now, read and written
/// under SETTING, so a change `updated` made since boot stays and no
/// BOOTREC_SET lands between the read and the write. `why` is for the log.
fn commit(slot: Slot, why: &str) {
    let epoch = own_release().map_or(0, |(_, epoch)| epoch);
    let committed = bootslot::glue::commit_step(
        || SETTING.lock(),
        || read_record().ok().flatten(),
        slot,
        epoch,
        |nv| set_held(nv.record, nv.one_shot),
    );
    let Some(committed) = committed else {
        log!("slots: no record to commit {} in", entry_id(slot));
        return;
    };
    match committed {
        Ok(()) => {
            log!("slots: {} {why} and is committed", entry_id(slot));
            COMMITTED.store(true, Ordering::SeqCst);
            crate::watchdog::disarm();
        }
        Err(error) => log!("slots: cannot commit {}: {error:?}", entry_id(slot)),
    }
}

fn in_r(had_record: bool, before: Nv, mut nv: Nv) {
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
                }
                Err(ArmFailed::OneShot(error)) => finish(&nv, Err(error)),
                Ok(()) => finish(&nv, Ok(())),
            }
        }
        InR::Stay => {
            log!("slots: nothing bootable; R stays up");
            if let Err(error) = write(&before, &nv) {
                log!("slots: SetVariable failed: {error:?}");
            }
        }
    }
}

/// ADR 0008 section 5's required checks: the supervisor running and the shell
/// serving, which the shell's endpoint shows, since only the supervisor starts
/// it. `kai-data` mounted and the compositor's frame join later.
fn checks_pass() -> bool {
    for _ in 0..CHECKS_MS / 50 {
        if ipc::server_of("shell").is_some() {
            return true;
        }
        threads::sleep_ms(50);
    }
    false
}

/// `test=update`: the boot comes up as a normal one, then `updated step=check`
/// stages the other slot and restarts into it. Fails if it has not by then.
pub fn update_case() -> ! {
    on_boot(false);
    threads::sleep_ms(UPDATE_CASE_MS);
    crate::fail("update: updated did not restart into the staged slot");
}

/// `test=probation`: a trial boot comes up, the kernel sends the shell
/// `probation-lines=` requests (none for the idle rule), and the slot must
/// commit within a minute of probation's end.
pub fn probation_case() -> ! {
    on_boot(false);
    let Some(slot) = this_slot() else {
        crate::fail("probation: not on a slot disk");
    };
    let lines: u64 = word("probation-lines")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    for _ in 0..lines {
        if ipc::call("shell", b"1 + 1", 30_000).is_err() {
            crate::fail("probation: the shell did not answer");
        }
    }
    log!("probation: sent the shell {lines} requests");
    let wait = Probation::from_cmdline().ms * 4 + 60_000;
    for _ in 0..wait / PROBATION_TICK_MS {
        let firmware = matches!(read_record(), Ok(Some(record)) if record.slot(slot).successful);
        if COMMITTED.load(Ordering::SeqCst) && firmware {
            log!("probation: {} is committed", entry_id(slot));
            crate::test_exit(crate::qemu::ExitCode::Success);
        }
        threads::sleep_ms(PROBATION_TICK_MS);
    }
    crate::fail("probation: the slot never committed");
}

/// How long `update_case` waits for `updated` to stage and restart.
const UPDATE_CASE_MS: u64 = 240_000;

/// `KaiBootState` as the firmware holds it, for BOOTREC_GET.
pub fn record() -> Result<Option<Record>, &'static str> {
    read_record().map_err(Unread::message)
}

/// Whether this boot's slot is committed, for SLOT_WRITE's rule on R.
pub fn active_committed() -> bool {
    match (this_slot(), read_record()) {
        (Some(slot), Ok(Some(record))) => record.slot(slot).successful,
        _ => false,
    }
}

/// Why BOOTREC_SET did not set the record.
#[derive(Clone, Copy, Debug)]
pub enum SetError {
    /// [`bootslot::may_set`] refuses it.
    Refused(Refused),
    /// The record the firmware holds cannot be read.
    Unreadable,
    Efi(efi::Error),
}

/// BOOTREC_SET: writes `record` as given and the one-shot for `one_shot`, if
/// [`bootslot::may_set`] allows them over the record the firmware holds, and
/// keeps them as what the fault path writes from.
pub fn set(record: Record, one_shot: Option<Slot>) -> Result<(), SetError> {
    let _setting = SETTING.lock();
    set_held(record, one_shot)
}

/// [`set`], with SETTING held.
fn set_held(record: Record, one_shot: Option<Slot>) -> Result<(), SetError> {
    // In [`bootslot::glue::bootrec_set`]: checked against the record the
    // firmware holds now and UP_LOST. In [`bootslot::set_writes`]'s order:
    // the fault path is told the record before it is written, so a fault just
    // after the write never writes the record before back (a commit's floors
    // would fall), and told the old one again if the write fails. The fault
    // path deletes the one-shot whatever BOOTED holds, so only the record is
    // kept.
    let mut old = None;
    bootslot::glue::bootrec_set(
        bootslot::may_set,
        || read_record().map_err(|_| ()),
        UP_LOST.load(Ordering::SeqCst),
        this_slot(),
        &record,
        one_shot,
        || {
            bootslot::set_writes(
                |told| match told {
                    bootslot::Told::New => {
                        old = keep_booted(|nv| core::mem::replace(&mut nv.record, record));
                    }
                    bootslot::Told::Old => {
                        if let Some(old) = old.take() {
                            keep_booted(|nv| nv.record = old);
                        }
                    }
                },
                || efi::set_variable(&KAI, RECORD, NV_BS_RT, &record.encode()),
                || write_one_shot(one_shot),
            )
        },
    )
    .map_err(|failed| match failed {
        SetFailed::Refused(refused) => SetError::Refused(refused),
        SetFailed::Unreadable => SetError::Unreadable,
        SetFailed::Write(error) => SetError::Efi(error),
    })
}

/// POWER_REBOOT's reset: once a BOOTREC_SET under way has written both its
/// variables, and no firmware call is running ([`efi::reset_after_calls`]).
/// The caller checks [`lever_done`] first. The lock's holder may be a thread
/// preempted on this CPU, so the wait sleeps rather than spins.
pub fn reset_when_set() -> ! {
    hold_setting();
    efi::reset_after_calls()
}

/// [`reset_when_set`]'s wait, then the machine turns off
/// ([`efi::power_off_after_calls`]).
pub fn power_off_when_set() -> ! {
    hold_setting();
    efi::power_off_after_calls()
}

/// Takes SETTING for good: no BOOTREC_SET starts after, and one under way
/// finished both its writes.
fn hold_setting() {
    let held = loop {
        match SETTING.try_lock() {
            Some(held) => break held,
            None => threads::sleep_ms(1),
        }
    };
    core::mem::forget(held);
}

/// Changes what the fault path writes from, if this boot keeps it.
fn keep_booted<T>(change: impl FnOnce(&mut Nv) -> T) -> Option<T> {
    BOOTED.lock().as_mut().map(|(nv, _)| change(nv))
}

/// From the fault path: records the fault in this boot's slot and deletes the
/// one-shot, so R boots next. Does nothing off a slot image or in R, and
/// writes nothing when the firmware must not be entered: then `fault::reset`
/// reboots without it.
pub fn on_fault() {
    let Some((before, slot)) = BOOTED.try_lock().and_then(|mut b| b.take()) else {
        return;
    };
    // The fault goes unrecorded. R boots next unless this boot had armed its
    // own slot again; a trial's tries bound that loop (ADR 0008, "fault").
    match efi::after_fault() {
        Ok(()) => {}
        Err(efi::Busy::InCall) => {
            log!(
                "slots: a fault inside a firmware call; not recorded in {}",
                entry_id(slot)
            );
            return;
        }
        Err(efi::Busy::Held) => {
            log!(
                "slots: a firmware call did not end; the fault is not recorded in {}",
                entry_id(slot)
            );
            return;
        }
    }
    let mut after = before;
    bootslot::fault(&mut after, slot, FAULT_PANIC, 0);
    // The one-shot is deleted whatever BOOTED remembers of it (a fault just
    // after set() wrote one may come before BOOTED was told), so R boots next.
    let written = bootslot::fault_writes(|| write_record(&before, &after), || write_one_shot(None));
    match written {
        Ok(()) => log!("slots: fault recorded in {}; R boots next", entry_id(slot)),
        Err(error) => log!("slots: cannot record the fault: {error:?}"),
    }
    efi::reset_after_fault()
}
