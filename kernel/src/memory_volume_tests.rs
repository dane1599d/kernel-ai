//! `test=mem-volume` (row M1 of `docs/plans/agents-os.md`): a purged record
//! is in no snapshot of the `memory` volume after a reboot, on the real
//! shell, `fs` and disk. The mock model answers each line by its words
//! (`xtask/src/mock_llm/acts.rs`).
//!
//! Boot 1:
//! 1. The person's lines keep memory 1, [`FORGOTTEN`], and memory 2,
//!    [`KEPT`], each an action whose undo snapshot `memory` keeps an hour.
//! 2. `forget memory 1` trashes memory 1: the list shows memory 2 alone.
//!
//! Boot 2 (`after`), on the same disk, its firmware date 30 minutes on
//! (xtask's `memvol`): `fs`'s clock carries across the reboot, so memory 1
//! has been in the trash past its 10-minute undo, and the shell's sweep,
//! which runs before the first use of the store, drops it with every
//! snapshot that held it (`Fs::purge`).
//! 3. The list shows memory 2 alone.
//! 4. `undo` brings back no forgotten memory, whatever it answers.
//!
//! Once boot 2 passes, xtask reads the disk on the host: no tree of the
//! volume, live or any snapshot's, holds memory 1's words, and the snapshots
//! that never held it are kept (they have not had their hour), so the purge
//! dropped the others. kaifs's host tests hold the purge and the retention
//! on their own (`kaifs/tests/agent_volumes.rs`), and the sweep's choice of
//! what to drop is host-tested in `shellcore/src/tests/memory_review.rs`.

use crate::app_editor_files_tests::shell;
use crate::{ipc, log, threads};
use alloc::string::String;

const CASE: &str = "mem-volume";
/// Memory 1's words, forgotten in boot 1.
const FORGOTTEN: &str = "I use metric units";
/// Memory 2's words, kept.
const KEPT: &str = "my sister is Ana";
const REMEMBER_1: &str = "remember that I use metric units";
const REMEMBER_2: &str = "remember that my sister is Ana";
const LIST: &str = "what do you remember about me";
const FORGET: &str = "forget memory 1";
/// How long the shell has to start serving.
const START_MS: u64 = 120_000;
const POLL_MS: u64 = 250;

/// The shell's answer to `line`, which must start with `want`.
fn expect(line: &str, want: &str) -> Result<String, &'static str> {
    let reply = shell(line)?;
    log!("{CASE}: {line:?} answered {:?}", reply.trim_end());
    match reply.starts_with(want) {
        true => Ok(reply),
        false => Err("mem-volume: a line got the wrong answer"),
    }
}

/// Waits for the shell to serve its lines.
fn shell_up() -> Result<(), &'static str> {
    for _ in 0..START_MS / POLL_MS {
        if ipc::server_of("shell").is_some() {
            return Ok(());
        }
        threads::sleep_ms(POLL_MS);
    }
    Err("mem-volume: the shell never started")
}

/// What `memory_list` must show once memory 1 is forgotten.
fn kept_alone() -> String {
    alloc::format!("ok memory 2: {KEPT}")
}

pub fn check(after: bool) -> Result<(), &'static str> {
    shell_up()?;
    match after {
        false => before(),
        true => after_reboot(),
    }
}

/// Boot 1: memories 1 and 2 kept, memory 1 forgotten.
fn before() -> Result<(), &'static str> {
    expect(REMEMBER_1, "ok Kai will remember that (memory 1)")?;
    expect(REMEMBER_2, "ok Kai will remember that (memory 2)")?;
    let listed = expect(LIST, "ok ")?;
    let one = alloc::format!("memory 1: {FORGOTTEN}");
    if !listed.contains(&one) || !listed.contains(&alloc::format!("memory 2: {KEPT}")) {
        return Err("mem-volume: the list does not show memories 1 and 2");
    }
    log!("{CASE}: the person's lines kept memories 1 and 2");
    expect(FORGET, "ok Memory 1 forgotten")?;
    if expect(LIST, "ok ")?.trim_end() != kept_alone() {
        return Err("mem-volume: a forgotten memory is still listed");
    }
    log!("{CASE}: memory_forget trashed memory 1, and memory 2 stays");
    Ok(())
}

/// Boot 2: the sweep has dropped memory 1, and nothing brings it back.
fn after_reboot() -> Result<(), &'static str> {
    if expect(LIST, "ok ")?.trim_end() != kept_alone() {
        return Err("mem-volume: after the reboot the list is not memory 2 alone");
    }
    log!("{CASE}: after the reboot, memory_list shows memory 2 alone");
    let undo = shell("undo")?;
    log!("{CASE}: \"undo\" answered {:?}", undo.trim_end());
    let listed = expect(LIST, "ok ")?;
    if listed.contains(FORGOTTEN) || undo.contains(FORGOTTEN) {
        return Err("mem-volume: undo after the reboot brought memory 1 back");
    }
    log!("{CASE}: undo after the reboot brought back no forgotten memory");
    Ok(())
}
