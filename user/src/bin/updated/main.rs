//! The update service (ADR 0008 §10), the only holder of an `Update` handle:
//! the slots R, A and B, the boot record and the update disk.
//!
//! `step=update` (`disk.rs`) takes the update from the update disk: a TUF
//! repository, checked by `kaituf` against the root this slot was built with,
//! whose target `slot.img` it streams into the other slot, hashing as it
//! writes; a target that does not match is refused and its slot never boots.
//!
//! `step=check` exercises the calls for the `update-stage` case:
//!
//! 1. SLOT_INFO for each slot, and the slot this boot runs in;
//! 2. SLOT_WRITE refused for the active slot, and for R while it is a trial;
//! 3. BOOTREC_SET refused for a record whose CRC fails, and for a one-shot that
//!    names a slot being written;
//! 4. *stage*: the other slot marked Updating, the active slot's image (its
//!    FAT32 volume, not the whole partition) copied into it in 128 KiB writes,
//!    flushed, read back and compared, then a trial of release 2;
//! 5. *restart into* it: BOOTREC_SET with the restart flag.
//!
//! `step=rebase` holds a record read while the slot is a trial until
//! probation commits it, then sets it, so BOOTREC_SET's Busy and `set`'s
//! rebase run (the `slot-rebase` case).
//!
//! `step=models` exercises the model channel (`models.rs`) for the `models`
//! case: the list, the import of the import disk's fixture, and `model_use`.
//! `step=probation`, that case's next boot, waits until the trial is kept or
//! rolled back. Neither restarts into a slot: each leaves `case-<step>.done`
//! in `/system/updates`, which ends the boot (the kernel's
//! `model_import_tests`).
//!
//! It prints a line for each step that passed, or `updated: FAIL ...`. With no
//! step, as every boot with a shell plans it (`kabi::plan::with_updated`), it
//! does nothing at boot but settle a model trial left pending. Then, with
//! `serve` in its plan line, it answers the shell's `update`, model requests and the
//! model manager's window's `models` read, and judges a model on trial;
//! without, it idles: the supervisor would restart an exited service.

#![no_std]
#![no_main]

extern crate alloc;

mod disk;
mod download;
mod embedder;
mod folders;
mod models;
mod offers;
mod online;
mod request;
mod restore;
mod split;
mod window;

use alloc::format;
use alloc::string::String;
use alloc::vec;
use bootslot::{Nv, Record, Slot};
use kabi::Error;
use kabi::handle::{Handle, HandleInfo, Kind, MAX_STARTUP, MAX_TRANSFER, RecvInfo};
use kabi::update::{BLOCK, DISK, IMPORT, MAX_IO, NONE, SECTOR, WRITABLE};
use modelchan::asker::Asker;
use updatenet::blocks;
use user::{println, sys};

user::entry!(main);

/// How long to wait for the boot lever's record.
const LEVER_WAIT_MS: u64 = 120_000;
/// The release the check stages.
const STAGED_RELEASE: u32 = 2;
/// Sectors between short sleeps while copying: the disk calls do not block, and
/// a process that runs 5 s without blocking is killed as a runaway.
const YIELD_EVERY: u64 = 2 * 1024 * 1024 / SECTOR;

fn main() -> i32 {
    let mut args = [0u8; 128];
    let len = sys::args(&mut args).unwrap_or(0);
    let args = core::str::from_utf8(&args[..len]).unwrap_or("");
    let step = args
        .split_whitespace()
        .find_map(|w| w.strip_prefix("step="));
    let Some(handle) = startup_update() else {
        println!("updated: FAIL no Update handle at startup");
        idle();
    };
    // The kernel's boot lever writes the record first; until it has, the boot
    // record answers Busy. A boot off a slot image has no lever, and answers at
    // once.
    let mut waits = 0;
    while waits < LEVER_WAIT_MS / 100 && sys::bootrec_get(handle) == Err(Error::Busy) {
        sys::sleep_ms(100);
        waits += 1;
    }
    match waits {
        0 => println!("updated: the boot record answered at once"),
        n if n == LEVER_WAIT_MS / 100 => {
            println!("updated: the boot record was still Busy after {LEVER_WAIT_MS} ms")
        }
        n => println!(
            "updated: the boot record answered after the boot lever ({} ms)",
            n * 100
        ),
    }
    // `step=rebase` reads its record now, before reconcile and the model
    // channel, which take long enough for an idle probation to commit first.
    let stale = (step == Some("rebase")).then(|| rebase_read(handle));
    // Every start first settles an update left in flight (`restore.rs`).
    let reconciled = restore::reconcile(handle);
    if let Ok(outcome) = reconciled
        && outcome != restore::Outcome::Nothing
    {
        println!("updated: reconciled: {outcome:?}");
    }
    // The model channel: a trial the last boot left is settled before anything
    // waits on `llm` (`models.rs`). The plan line's one route is to `llm`. A
    // start again within the boot (the supervisor's `restart=N`, N > 0)
    // judges a trial it finds by what `llm` says this boot runs.
    let folders = folders::Folders::from_startup().ok();
    let test = args.split_whitespace().any(|w| w == "fetch=test");
    let (hosts, lists) = (offers::hosts(test), download::lists(test));
    let mut channel = folders
        .as_ref()
        .and_then(|f| models::Channel::open(handle, f, user::route(0), hosts, lists));
    let again = modelchan::trial::started_again(args);
    if let Some(channel) = &mut channel
        && let Err(why) = channel.at_boot(again)
    {
        println!("updated: model trial: {why}");
    }
    let undone = reconciled == Ok(restore::Outcome::Restored);
    let result = match (step, reconciled) {
        (_, Err(why)) => Err(why),
        (Some("check"), _) => check(handle),
        (Some("rebase"), _) => stale
            .unwrap_or_else(|| Err(String::from("rebase: no record read")))
            .and_then(|(running, stale)| rebase_check(handle, running, &stale))
            .map(|()| restart_here(handle)),
        (Some("models"), _) => models_check(channel.as_mut()),
        (Some("download"), _) => download_check(channel.as_mut()),
        (Some("probation"), _) => probation_check(channel.as_mut()),
        (Some("update"), _) => {
            let now = !args.split_whitespace().any(|w| w == "restart=window");
            disk::update(handle, now, |_, _| Ok(())).map(|staged| {
                if !now {
                    window::wait(handle, staged, args);
                }
            })
        }
        // The same from the online repository, over TLS (P5 task 10).
        (Some("online"), _) => {
            let now = !args.split_whitespace().any(|w| w == "restart=window");
            online::update(handle, now, args).map(|staged| {
                if !now {
                    window::wait(handle, staged, args);
                }
            })
        }
        // The rollback case: the reconcile is the step, then the boot ends.
        (Some("reconcile"), Ok(_)) => {
            if args.split_whitespace().any(|w| w == "after=restart") {
                restart_here(handle);
            }
            Ok(())
        }
        _ => Ok(()),
    };
    // The model steps restart into no slot: the kernel's half of their case
    // ends the boot once this marker is there, after their lines.
    if let (Ok(()), Some(step @ ("models" | "probation" | "download")), Some(channel)) =
        (&result, step, channel.as_ref())
        && let Err(why) = channel.mark_done(step)
    {
        println!("updated: FAIL cannot leave case-{step}.done: {why}");
    }
    if let Err(why) = result {
        println!("updated: FAIL {why}");
        // In the update cases, a refused update ends the boot too, back into
        // the slot that is running, so the next boot shows what it left.
        if args.split_whitespace().any(|w| w == "after=restart") {
            restart_here(handle);
        }
    }
    serve(handle, undone, channel)
}

/// The `model-download` case's step (P5 task 9): what is offered with the
/// mock's hosts, the one ask, and the download of the role's `fixture-dl`
/// through the mock's redirect and its cuts, stepped as the serve loop steps
/// it, until the store holds it.
fn download_check(channel: Option<&mut models::Channel>) -> Result<(), String> {
    const ID: &str = "fixture-dl";
    const TICK_MS: u64 = 1;
    let channel = channel.ok_or("no model store")?;
    let offers = channel.answer("models offers");
    let lines: alloc::vec::Vec<&str> = offers.lines().skip(1).collect();
    println!("updated: models offers: {}", lines.join(" | "));
    println!(
        "updated: models ask {ID}: {}",
        channel.answer(&format!("models ask {ID}"))
    );
    let started = channel.answer(&format!("models download {ID}"));
    println!("updated: {started}");
    if !started.starts_with("ok downloading ") {
        return Err(started);
    }
    while channel.downloading() {
        channel.tick();
        sys::sleep_ms(TICK_MS);
    }
    let end = channel.answer("models progress");
    println!("updated: models progress: {end}");
    if end != format!("ok downloaded {ID}") {
        return Err(end);
    }
    let listed = channel.answer("models");
    let models = modelchan::listing::parse(&listed)?;
    let row = models.find(ID).ok_or("the list names no fixture-dl")?;
    if !models.store.blobs.iter().any(|b| b.sha256 == row.sha256) {
        return Err(String::from("the store does not hold fixture-dl"));
    }
    println!("updated: the store holds {ID}, as the role signs it");
    embedder_check(channel)
}

/// The rest of `model-download`: the role's `fixture-embedder`, which is asked
/// for by name and never offered, and is stored apart from the models.
fn embedder_check(channel: &mut models::Channel) -> Result<(), String> {
    const ID: &str = "fixture-embedder";
    let offers = channel.answer("models offers");
    println!("updated: embedder offers none: {}", !offers.contains(ID));
    println!(
        "updated: models ask {ID}: {}",
        channel.answer(&format!("models ask {ID}"))
    );
    let started = channel.answer(&format!("models download {ID}"));
    println!("updated: {started}");
    if !started.starts_with("ok downloading ") {
        return Err(started);
    }
    while channel.downloading() {
        channel.tick();
        sys::sleep_ms(1);
    }
    let end = channel.answer("models progress");
    println!("updated: models progress: {end}");
    if end != format!("ok downloaded {ID}") {
        return Err(end);
    }
    embedder::stored_apart(channel.store, &channel.answer("models"), ID)?;
    println!("updated: the embedder is in embedder/ by its SHA-256 and in no list of models");
    Ok(())
}

/// How long `step=rebase` waits for probation to commit this slot.
const REBASE_WAIT_MS: u64 = 120_000;

/// `step=rebase`, the `slot-rebase` case (#1567's review): the record read
/// while this slot is a trial, as a stage's is, and set only once probation
/// has committed the slot. BOOTREC_SET answers Busy, since the set would drop
/// the commit, and [`set`] rebases it onto the commit and sets it again; the
/// next boot finds the slot committed.
///
/// The read is [`rebase_read`], right after the boot lever: by the time the
/// step runs, after reconcile and the model channel, probation may well have
/// committed the slot (#1598's review).
fn rebase_read(handle: Handle) -> Result<(Slot, Nv), String> {
    let running = sys::slot_info(handle, 1)
        .map_err(|e| format!("SLOT_INFO: {e:?}"))
        .and_then(|info| slot_of(info.active))?;
    let stale = Nv {
        record: record(handle)?,
        one_shot: Some(running),
    };
    if stale.record.slot(running).successful {
        return Err(format!("rebase: {running:?} is committed already"));
    }
    println!("updated: rebase: read the record while {running:?} is a trial");
    Ok((running, stale))
}

/// The rest of `step=rebase`: waits for the commit, then sets `stale`.
fn rebase_check(handle: Handle, running: Slot, stale: &Nv) -> Result<(), String> {
    let mut waited = 0;
    while !record(handle)?.slot(running).successful {
        if waited >= REBASE_WAIT_MS {
            return Err(format!("rebase: {running:?} never committed"));
        }
        sys::sleep_ms(500);
        waited += 500;
    }
    println!("updated: rebase: {running:?} is committed; setting the record read before");
    set(handle, stale, false)?;
    if !record(handle)?.slot(running).successful {
        return Err(format!("rebase: the set dropped {running:?}'s commit"));
    }
    println!("updated: rebase: {running:?}'s commit stayed");
    Ok(())
}

/// The `models` case's second boot: the trial `at_boot` began, judged from
/// `llm`'s health until it is kept or rolled back.
fn probation_check(channel: Option<&mut models::Channel>) -> Result<(), String> {
    const TICK_MS: u64 = 100;
    let channel = channel.ok_or("no model store")?;
    while channel.on_trial() {
        channel.tick();
        sys::sleep_ms(TICK_MS);
    }
    Ok(())
}

/// The `models` case's step: the list, the import disk's model imported, and
/// `model_use` of it for the next restart.
fn models_check(channel: Option<&mut models::Channel>) -> Result<(), String> {
    let channel = channel.ok_or("no model store")?;
    let listed = |channel: &mut models::Channel| {
        let text = channel.answer("models");
        modelchan::listing::parse(&text).map_err(|why| format!("models: {why}: {text}"))
    };
    let before = listed(channel)?;
    println!(
        "updated: models: {} signed, {} stored",
        before.signed.len(),
        before.store.blobs.len()
    );
    let started = channel.answer("models import");
    if !started.starts_with("ok importing ") {
        return Err(format!("models import: {started}"));
    }
    println!("updated: {started}");
    let ended = loop {
        channel.tick();
        let progress = channel.answer("models progress");
        if !progress.starts_with("ok ") || !progress.as_bytes()[3].is_ascii_digit() {
            break progress;
        }
    };
    let Some(id) = ended.strip_prefix("ok imported ") else {
        return Err(format!("models import ended: {ended}"));
    };
    let after = listed(channel)?;
    let sha = after
        .signed
        .iter()
        .find(|s| s.id == id)
        .map(|s| s.sha256)
        .ok_or("the imported model is not in the role")?;
    if !after.store.blobs.iter().any(|b| b.sha256 == sha) {
        return Err(String::from("the imported model is not in the store"));
    }
    let used = channel.answer(&format!("models use {}", comp_models::hex(&sha)));
    if !used.starts_with("ok next ") {
        return Err(format!("models use: {used}"));
    }
    println!("updated: model_use {id}: the next restart uses it, on trial");
    Ok(())
}

/// Who called, by the name the kernel gave the process from its plan line:
/// the shell may send every model request (K, 2026-10-30), the model manager's
/// window only `models`, and anyone else nothing (`modelchan::asker`). Never
/// pid 0.
fn asker(pid: u64) -> Asker {
    let Ok(metrics) = sys::metrics() else {
        return Asker::Other;
    };
    let count = (metrics.process_count as usize).min(metrics.processes.len());
    metrics.processes[..count]
        .iter()
        .find(|p| p.pid == pid && pid != 0)
        .map_or(Asker::Other, |p| Asker::of(p.name()))
}

/// Answers the shell's model requests, and the model manager's window's list,
/// on `updated`'s endpoint, and between them judges a trial and moves an import
/// on; with no endpoint, only that.
/// Every request is at most [`REQUEST`] bytes and every answer one message.
/// With no model store (no `fs`), each model request is answered at once that there
/// is none, so the shell never waits on it.
fn serve(handle: Handle, mut undone: bool, mut channel: Option<models::Channel>) -> ! {
    const REQUEST: usize = 128;
    // One byte more than a request may be: the kernel cuts a longer one to
    // the buffer, so a full buffer means too long.
    let mut request = [0u8; REQUEST + 1];
    loop {
        let wait = channel.as_ref().map_or(IDLE_MS, wait_ms);
        let mut info = RecvInfo::default();
        match sys::recv_h(&mut request, wait, &mut info) {
            Ok(len) => {
                let count = (info.handle_count as usize).min(MAX_TRANSFER);
                for moved in &info.handles[..count] {
                    let _ = sys::handle_close(Handle(*moved));
                }
                let text = core::str::from_utf8(&request[..len.min(REQUEST)]).unwrap_or("");
                let asked = asker(info.caller_pid).may_ask(text);
                let mut reply = match (asked, len > REQUEST) {
                    (Err(why), _) => format!("err {why}"),
                    (Ok(()), true) => String::from("err request too long"),
                    (Ok(()), false) if modelchan::osupdate::wait_ms(text).is_some() => {
                        let idle = !channel.as_ref().is_some_and(|c| c.busy());
                        request::answer(handle, &mut undone, info.caller_pid, idle, text)
                    }
                    (Ok(()), false) => match channel.as_mut() {
                        Some(channel) => channel.answer(text),
                        None => String::from("err there is no model store: no data disk"),
                    },
                };
                let mut end = reply.len().min(kabi::MAX_MESSAGE);
                while !reply.is_char_boundary(end) {
                    end -= 1;
                }
                reply.truncate(end);
                let _ = sys::svc_reply(reply.as_bytes());
            }
            Err(Error::TimedOut) => channel.iter_mut().for_each(tick),
            // No `serve` in the plan line (Permission): work without serving.
            Err(Error::NotFound | Error::Permission) => {
                let Some(channel) = channel.as_mut() else {
                    idle()
                };
                loop {
                    tick(channel);
                    sys::sleep_ms(wait_ms(channel));
                }
            }
            // Anything else is one receive gone wrong, not the end of serving
            // (K's review of #447).
            Err(why) => {
                println!("updated: a receive failed: {why:?}");
                channel.iter_mut().for_each(tick);
                sys::sleep_ms(1_000);
            }
        }
    }
}

/// The wait for a request with nothing else to do.
const IDLE_MS: u64 = 60_000;

/// Whether an import is reading: its next step is ready at once. A download
/// may be waiting out a failed chunk, and a trial waits on `llm`.
fn importing(channel: &models::Channel) -> bool {
    channel.busy() && !channel.downloading() && !channel.on_trial()
}

/// The wait for a request between two passes of work.
fn wait_ms(channel: &models::Channel) -> u64 {
    match channel.busy() {
        // Not 0, which is the longest wait there is.
        true if importing(channel) => 1,
        true => 10,
        false => IDLE_MS,
    }
}

fn tick(channel: &mut models::Channel) {
    modelchan::import::pass(sys::time_ns, || {
        channel.tick();
        importing(channel)
    });
}

/// Restarts into the slot this boot runs in, with the record as it stands.
fn restart_here(handle: Handle) {
    let active = sys::slot_info(handle, 1)
        .map_err(|e| format!("SLOT_INFO: {e:?}"))
        .and_then(|info| slot_of(info.active));
    let (record, active) = match (record(handle), active) {
        (Ok(record), Ok(active)) => (record, active),
        (Err(why), _) | (_, Err(why)) => {
            println!("updated: FAIL restart here: {why}");
            return;
        }
    };
    println!("updated: restarting into the running slot");
    let nv = Nv {
        record,
        one_shot: Some(active),
    };
    if let Err(why) = set(handle, &nv, true) {
        println!("updated: FAIL {why}");
    }
}

pub(crate) fn idle() -> ! {
    loop {
        sys::sleep_ms(60_000);
    }
}

fn startup_update() -> Option<Handle> {
    let mut handles = [HandleInfo::default(); MAX_STARTUP];
    let count = sys::startup(&mut handles).ok()?;
    handles[..count.min(MAX_STARTUP)]
        .iter()
        .find(|h| h.kind() == Some(Kind::Update))
        .map(|h| Handle(h.handle))
}

pub(crate) fn slot_of(raw: u64) -> Result<Slot, String> {
    Slot::ALL
        .into_iter()
        .find(|s| *s as u64 == raw)
        .ok_or_else(|| format!("no slot {raw}"))
}

pub(crate) fn record(handle: Handle) -> Result<Record, String> {
    let bytes = sys::bootrec_get(handle).map_err(|e| format!("BOOTREC_GET: {e:?}"))?;
    Record::decode(&bytes)
        .ok_or_else(|| String::from("BOOTREC_GET gave a record that does not decode"))
}

fn check(handle: Handle) -> Result<(), String> {
    let info = |slot| sys::slot_info(handle, slot).map_err(|e| format!("SLOT_INFO {slot}: {e:?}"));
    let (r, a, b) = (info(0)?, info(1)?, info(2)?);
    let active = slot_of(a.active)?;
    let other = active.other().ok_or("this boot runs in R")?;
    println!(
        "updated: slots R {} A {} B {} sectors; this boot runs in {active:?}",
        r.sectors, a.sectors, b.sectors
    );
    let sector = [0u8; SECTOR as usize];
    if sys::slot_write(handle, active as u64, 0, &sector) != Err(Error::Permission) {
        return Err(String::from("SLOT_WRITE took the active slot"));
    }
    println!("updated: SLOT_WRITE refuses the active slot");
    // R is writable from a committed slot, so it is probed only from a trial:
    // a write from a committed one would zero R's first sector.
    if !record(handle)?.slot(active).successful {
        let r_write = sys::slot_write(handle, 0, 0, &sector);
        if r_write != Err(Error::Permission) || r.flags & WRITABLE != 0 {
            return Err(String::from("SLOT_WRITE took R from a trial slot"));
        }
        println!("updated: SLOT_WRITE refuses R from a trial slot");
    }
    import_disk(handle)?;

    let mut nv = Nv {
        record: record(handle)?,
        one_shot: Some(active),
    };
    // As the update disk's stage: never over the committed slot from a trial.
    if !bootslot::may_stage(&nv.record, active) {
        return Err(format!(
            "refused: {active:?} is a trial and {other:?} is committed; staging {other:?} would leave nothing to fall back to"
        ));
    }
    // Before anything is staged: the running slot's image at its own size, as
    // an update writes one. That is its FAT32 volume, not the whole partition,
    // which is larger (ADR 0008 §1), rounded up to whole blocks ([`BLOCK`]);
    // past the volume is the partition's. The room rule is the update's own.
    let room = info(other as u64)?.sectors;
    let sectors =
        blocks::copy_sectors(image_sectors(handle, active as u64)?, room).map_err(|why| {
            format!("refused: {active:?}'s image cannot be copied into {other:?}: {why}")
        })?;
    let mut bad = nv.record.encode();
    bad[10] ^= 0xFF;
    if sys::bootrec_set(handle, &bad, NONE, false) != Err(Error::Invalid) {
        return Err(String::from("BOOTREC_SET took a record whose CRC fails"));
    }
    bootslot::stage_begin(&mut nv, other);
    if sys::bootrec_set(handle, &nv.record.encode(), other as u64, false) != Err(Error::Invalid) {
        return Err(String::from("BOOTREC_SET armed a slot being written"));
    }
    set(handle, &nv, false)?;
    println!("updated: BOOTREC_SET refuses a bad record and arming a slot being written");

    copy(handle, active as u64, other as u64, sectors)?;
    bootslot::stage_end(&mut nv, other, STAGED_RELEASE);
    bootslot::restart_into(&mut nv, other);
    println!(
        "updated: staged {other:?} as release {STAGED_RELEASE}: {} MiB written, flushed and read back",
        // `copy_sectors` worked these out from bytes, so they fit `u64` bytes.
        (sectors * SECTOR) >> 20
    );
    println!("updated: restarting into {other:?}");
    set(handle, &nv, true)
}

/// The import disk, when one is attached (P4 task 10): SLOT_INFO and SLOT_READ
/// take it as the update disk, and SLOT_WRITE refuses it, as it does the update
/// disk.
fn import_disk(handle: Handle) -> Result<(), String> {
    let Ok(info) = sys::slot_info(handle, IMPORT) else {
        return Ok(());
    };
    let mut first = [0u8; SECTOR as usize];
    sys::slot_read(handle, IMPORT, 0, &mut first).map_err(|e| format!("SLOT_READ: {e:?}"))?;
    if !first.starts_with(&kabi::model::MAGIC) {
        return Err(String::from(
            "the import disk does not start with GGUF's magic",
        ));
    }
    for disk in [IMPORT, DISK] {
        if sys::slot_write(handle, disk, 0, &first) != Err(Error::Permission) {
            return Err(format!("SLOT_WRITE did not refuse disk {disk}"));
        }
    }
    println!(
        "updated: the import disk reads, {} sectors of a GGUF file, and SLOT_WRITE refuses it",
        info.sectors
    );
    Ok(())
}

/// BOOTREC_SET of `nv`. A stage runs for minutes from the record it read,
/// and probation may commit the running slot meanwhile: BOOTREC_SET then
/// answers Busy rather than drop the commit, and the record is set again
/// with that commit in it (`bootslot::rebase`), once, since a boot commits
/// once.
pub(crate) fn set(handle: Handle, nv: &Nv, restart: bool) -> Result<(), String> {
    let one_shot = nv.one_shot.map_or(NONE, |s| s as u64);
    let mut result = sys::bootrec_set(handle, &nv.record.encode(), one_shot, restart);
    if result == Err(Error::Busy) {
        let running = sys::slot_info(handle, 1)
            .map_err(|e| format!("SLOT_INFO: {e:?}"))
            .and_then(|info| slot_of(info.active))?;
        let firmware = record(handle)?;
        let mut mine = nv.record;
        if bootslot::rebase(&mut mine, &firmware, running) {
            println!("updated: {running:?} committed meanwhile; setting the record again with it");
            result = sys::bootrec_set(handle, &mine.encode(), one_shot, restart);
        }
    }
    result
        .map(|_| ())
        .map_err(|e| format!("BOOTREC_SET: {e:?}"))
}

/// Sectors of the slot image in `slot`: its FAT32 volume's own size, from its
/// boot sector. xtask writes each slot's image at its files' size at the start
/// of a larger partition, as an update does.
fn image_sectors(handle: Handle, slot: u64) -> Result<u64, String> {
    let mut boot = [0u8; SECTOR as usize];
    sys::slot_read(handle, slot, 0, &mut boot).map_err(|e| format!("SLOT_READ: {e:?}"))?;
    let total = u32::from_le_bytes([boot[32], boot[33], boot[34], boot[35]]);
    if boot[510..] != [0x55u8, 0xAA] || total == 0 {
        return Err(format!("slot {slot} holds no FAT32 volume"));
    }
    Ok(u64::from(total))
}

/// Copies `sectors` sectors of slot `from` into slot `to`, flushes, and reads
/// them back. `sectors` must be whole blocks, so every write is: a count that
/// is not is refused before anything is written.
fn copy(handle: Handle, from: u64, to: u64, sectors: u64) -> Result<(), String> {
    if !sectors.is_multiple_of(BLOCK / SECTOR) {
        return Err(format!(
            "a slot copy of {sectors} sectors is not whole blocks"
        ));
    }
    let step = MAX_IO / SECTOR;
    let mut buf = vec![0u8; MAX_IO as usize];
    let mut back = vec![0u8; MAX_IO as usize];
    let mut at = 0;
    while at < sectors {
        let n = step.min(sectors - at);
        let bytes = (n * SECTOR) as usize;
        sys::slot_read(handle, from, at, &mut buf[..bytes])
            .map_err(|e| format!("SLOT_READ: {e:?}"))?;
        sys::slot_write(handle, to, at, &buf[..bytes]).map_err(|e| format!("SLOT_WRITE: {e:?}"))?;
        at += n;
        pause(at);
    }
    sys::slot_flush(handle, to).map_err(|e| format!("SLOT_FLUSH: {e:?}"))?;
    let mut at = 0;
    while at < sectors {
        let n = step.min(sectors - at);
        let bytes = (n * SECTOR) as usize;
        sys::slot_read(handle, from, at, &mut buf[..bytes])
            .map_err(|e| format!("SLOT_READ: {e:?}"))?;
        sys::slot_read(handle, to, at, &mut back[..bytes])
            .map_err(|e| format!("SLOT_READ: {e:?}"))?;
        if buf[..bytes] != back[..bytes] {
            return Err(format!("slot {to} reads back differently at sector {at}"));
        }
        at += n;
        pause(at);
    }
    Ok(())
}

/// Blocks for a moment every [`YIELD_EVERY`] sectors.
pub(crate) fn pause(at: u64) {
    if at.is_multiple_of(YIELD_EVERY) {
        sys::sleep_ms(1);
    }
}
