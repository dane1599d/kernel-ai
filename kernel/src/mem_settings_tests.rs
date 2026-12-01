//! `test=mem-settings` (row M3 of `docs/plans/agents-os.md`): Settings' "What
//! Kernel AI remembers" on the real shell, `fs`, `memory` volume, `desktop`
//! and Settings, driven by keys as a person drives it.
//!
//! 1. [`REMEMBER`], the person's own line, keeps memory 1, and Settings,
//!    started after it, lists it (its log says `settings: memories 1`).
//! 2. The harness's keys go to the last tab, type [`NEW`] into the page's
//!    words and press Change on memory 1. The shell asks on its card with the
//!    exact words ([`card`]); nothing changes until the harness's `y`, then
//!    `memory_list` shows the new words.
//! 3. The keys press Forget on memory 1: it is gone with no card.
//! 4. `undo`, typed at the shell inside the 10 minutes, brings it back.
//!
//! The shell's log names the rows and memory 1 and the click, and never the
//! memory's words, old or new.

use crate::agent_desk_tests::{START, click};
use crate::app_editor_files_tests::shell;
use crate::display::claim;
use crate::{ask_box, ipc, log, terminal, threads};
use alloc::string::String;

const CASE: &str = "mem-settings";
/// The shell with `files` and `state`, where the `memory` volume is.
pub const SHELL: &str = kabi::plan::SHELL_DESK_FILES;
/// Settings, started on demand once memory 1 exists: it reads the memories
/// when it starts.
pub const APPS: &str = "settings-window program=comphost caps=serve+component+call uses=desktop pages=8192 stack_pages=512 burst_ms=20000 version=1 start=demand";
const REMEMBER: &str = "remember that I use metric units";
const LIST: &str = "what do you remember about me";
const WORDS: &str = "I use metric units";
/// What the keys type for the edit (`xtask/src/cases/agent.rs`).
const NEW: &str = "i use imperial units";
/// Settings' start: comphost's, the component's compile, and its reads.
const OPEN_MS: u64 = 60_000;
const SETTINGS_READS_MS: u64 = 5_000;
/// Settings' title bar: it is the first window, and the click lands 60 px in.
const SETTINGS_TITLE: (i32, i32) = crate::ui_tests::DESK.window_title(0, 60);
const WAIT_MS: u64 = 120_000;
const POLL_MS: u64 = 250;

/// The shell's answer to `line`, which must start with `want`.
fn expect(line: &str, want: &str) -> Result<String, &'static str> {
    let reply = shell(line)?;
    log!("{CASE}: {line:?} answered {:?}", reply.trim_end());
    match reply.starts_with(want) {
        true => Ok(reply),
        false => Err("mem-settings: a line got the wrong answer"),
    }
}

fn wait(what: &'static str, mut done: impl FnMut() -> bool) -> Result<(), &'static str> {
    for _ in 0..WAIT_MS / POLL_MS {
        if done() {
            return Ok(());
        }
        threads::sleep_ms(POLL_MS);
    }
    log!("{CASE}: timed out waiting for {what}");
    Err(what)
}

/// Waits until `memory_list` answers `want`.
fn listed(want: &str) -> Result<(), &'static str> {
    let mut last = String::new();
    let seen = wait("the memories to be as the step left them", || {
        last = shell(LIST).unwrap_or_default();
        last.trim_end() == want
    });
    if seen.is_err() {
        log!(
            "{CASE}: memory_list answered {:?}, not {want:?}",
            last.trim_end()
        );
    }
    seen
}

/// The edit's card, which must show the old words and the new, answered by
/// the harness's `y`.
fn card() -> Result<(), &'static str> {
    if let Err(why) = wait("the edit's card", ask_box::shown) {
        log!("{CASE}: the card did not come: {}", terminal::card_state());
        return Err(why);
    }
    let question = ask_box::question().unwrap_or_default();
    let want = alloc::format!("Memory 1 says \"{WORDS}\". Change memory 1 to \"{NEW}\"? y/n");
    if question != want {
        log!("{CASE}: the card asked {question:?}");
        return Err("mem-settings: the card did not show the edit's exact words");
    }
    // A line typed now would let the card go, so that nothing changes before
    // the yes is host-tested (`shellcore/src/tests/memory_settings.rs`).
    log!("{CASE}: Change asked on the card with the exact words");
    log!("{CASE}: ready for keys");
    wait("the card's answer", || !ask_box::shown())
}

pub fn check() -> Result<(), &'static str> {
    threads::spawn("terminal", terminal::run, 0)?;
    wait("desktop to read its ask box", || {
        claim::showing() && ask_box::alive()
    })?;
    expect(REMEMBER, "ok Kai will remember that (memory 1)")?;
    // Settings starts with the first call to it, and reads the memories.
    ipc::call(
        "settings-window",
        livecore::rows::REQUEST.as_bytes(),
        OPEN_MS,
    )
    .map_err(|_| "mem-settings: Settings did not start")?;
    threads::sleep_ms(SETTINGS_READS_MS);
    let mut at = START;
    click(&mut at, SETTINGS_TITLE);
    log!("{CASE}: Settings is open; its keys change memory 1");
    log!("{CASE}: ready for keys");
    card()?;
    listed(&alloc::format!("ok memory 1: {NEW}"))?;
    log!("{CASE}: the card's y changed memory 1 to the words typed in Settings");
    // The keys go to Settings again, where Change still has the focus.
    click(&mut at, SETTINGS_TITLE);
    log!("{CASE}: ready for keys");
    listed("ok Kai remembers nothing yet")?;
    log!("{CASE}: Forget in Settings forgot memory 1 with no card");
    expect("undo", "ok Undone:")?;
    listed(&alloc::format!("ok memory 1: {NEW}"))?;
    log!("{CASE}: undo brought memory 1 back");
    let log = shell("log actlog")?;
    for named in [
        "edit (memory 1)",
        "forget (memory 1)",
        "user-click:settings",
    ] {
        if !log.contains(named) {
            log!("{CASE}: the log has no {named:?}");
            return Err("mem-settings: the shell's log does not name the change");
        }
    }
    if log.contains("metric") || log.contains("imperial") {
        return Err("mem-settings: the shell's log keeps a memory's words");
    }
    if ask_box::shown() {
        return Err("mem-settings: a card no step expects is up");
    }
    log!(
        "mem-settings: Settings listed memory 1, its edit asked on the card and changed it on y, its Forget forgot it, undo brought it back, and the log names no memory's words"
    );
    Ok(())
}
