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
//!
//! `test=mem-volume all` (`mem-volume-all`) forgets every memory at once,
//! with forget-all, whose yes only the card gives:
//!
//! Boot 1:
//! 1. The person's lines keep memories 1, 2 and 3 ([`ALL`]).
//! 2. [`FORGET_ALL`], typed in the Terminal, asks on `desktop`'s card to
//!    forget all 3; the harness's `y` allows it, and the list is empty.
//!
//! Boot 2, 30 minutes on as above: the sweep has dropped all three.
//! 3. The list shows no memory.
//! 4. `undo` brings none of them back, whatever it answers.
//!
//! xtask then reads the disk: no tree of the volume, live or any snapshot's,
//! holds any of the three's words.

use crate::agent_desk_tests::{START, TERM_TITLE, click, wait};
use crate::app_editor_files_tests::shell;
use crate::claim_tests::{type_keys, type_text};
use crate::display::claim;
use crate::{ask_box, input, ipc, log, process, terminal, threads};
use alloc::format;
use alloc::string::String;

const CASE: &str = "mem-volume";
/// The forget-all case's name, in its lines.
const ALL_CASE: &str = "mem-volume-all";
/// Memory 1's words, forgotten in boot 1.
const FORGOTTEN: &str = "I use metric units";
/// Memory 2's words, kept.
const KEPT: &str = "my sister is Ana";
const REMEMBER_1: &str = "remember that I use metric units";
const REMEMBER_2: &str = "remember that my sister is Ana";
const LIST: &str = "what do you remember about me";
const FORGET: &str = "forget memory 1";
/// The forget-all case's three memories: the line that keeps each, and its
/// words (`xtask/src/cases/memvol.rs`'s `ALL_WORDS`).
const ALL: [(&str, &str); 3] = [
    (REMEMBER_1, FORGOTTEN),
    (REMEMBER_2, KEPT),
    ("remember that my bike is blue", "my bike is blue"),
];
/// The person's line the mock model answers with `memory_forget_all`.
const FORGET_ALL: &str = "forget everything you remember about me";
/// The card's question for it.
const FORGET_ALL_ASKS: &str = "Forget all 3 memories with memory_forget_all()?";
/// What `memory_list` answers with no memory.
const NOTHING: &str = "ok Kai remembers nothing yet";
/// `y` down and up: a card's first arms it, the second answers it.
const YES: [u8; 2] = [0x15, 0x95];
/// Past the card's settle time, in which it takes no key (#864).
const SETTLE_MS: u64 = termcore::menu::SETTLE_MS + 300;
const KEY_MS: u64 = 1_000;
const MAX_YES: usize = 5;
/// How long the card and the forget after its yes have.
const CARD_MS: u64 = 60_000;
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

pub fn check(after: bool, all: bool) -> Result<(), &'static str> {
    shell_up()?;
    match (all, after) {
        (false, false) => before(),
        (false, true) => after_reboot(),
        (true, false) => before_all(),
        (true, true) => after_all(),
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

/// Polls `done` every [`POLL_MS`] for `ms`.
fn until(ms: u64, mut done: impl FnMut() -> bool) -> bool {
    for _ in 0..ms / POLL_MS {
        if done() {
            return true;
        }
        threads::sleep_ms(POLL_MS);
    }
    done()
}

/// Boot 1 of `all`: three memories kept, then all forgotten on the card's
/// Allow.
fn before_all() -> Result<(), &'static str> {
    threads::spawn("terminal", terminal::run, 0)?;
    wait(ALL_CASE, "desktop and term", || {
        claim::showing() && ask_box::alive() && !process::named("term").is_empty()
    })?;
    for (n, (line, _)) in ALL.iter().enumerate() {
        expect(
            line,
            &format!("ok Kai will remember that (memory {})", n + 1),
        )?;
    }
    let listed = expect(LIST, "ok ")?;
    let shown = |(n, (_, words)): (usize, &(&str, &str))| {
        listed.contains(&format!("memory {}: {words}", n + 1))
    };
    if !ALL.iter().enumerate().all(shown) {
        return Err("mem-volume-all: the list does not show memories 1, 2 and 3");
    }
    log!("{ALL_CASE}: the person's lines kept memories 1, 2 and 3");
    // term opens its window with its first call.
    threads::sleep_ms(3_000);
    let mut at = START;
    click(&mut at, TERM_TITLE);
    wait(
        ALL_CASE,
        "desktop to lend the keys to the terminal",
        input::leased,
    )?;
    type_text(FORGET_ALL);
    type_text("\n");
    if !until(CARD_MS, ask_box::shown) {
        log!("{ALL_CASE}: no card came: {}", terminal::card_state());
        return Err("mem-volume-all: forget-all did not ask on the card");
    }
    let asked = ask_box::question().unwrap_or_default();
    if !asked.starts_with(FORGET_ALL_ASKS) {
        log!("{ALL_CASE}: the card asked {asked:?}");
        return Err("mem-volume-all: the card asks about something else");
    }
    // A line now would let the card go: what it holds before the yes is
    // host-tested (`shellcore/src/tests/memory_review.rs`).
    log!("{ALL_CASE}: forget-all asked on the card to forget all 3 memories");
    yes()?;
    if !until(CARD_MS, || {
        shell(LIST).is_ok_and(|l| l.trim_end() == NOTHING)
    }) {
        return Err("mem-volume-all: the card's Allow left a memory listed");
    }
    log!("{ALL_CASE}: the card's Allow forgot all 3 memories, and the list is empty");
    Ok(())
}

/// `y` on the card, past its settle time, until it goes.
fn yes() -> Result<(), &'static str> {
    threads::sleep_ms(SETTLE_MS);
    for _ in 0..MAX_YES {
        for _ in 0..2 {
            type_keys(&YES);
            if until(KEY_MS, || !ask_box::shown()) {
                return Ok(());
            }
        }
    }
    Err("mem-volume-all: y on the card did not answer it")
}

/// Boot 2 of `all`: the sweep has dropped all three, and nothing brings one
/// back.
fn after_all() -> Result<(), &'static str> {
    if expect(LIST, "ok ")?.trim_end() != NOTHING {
        return Err("mem-volume-all: after the reboot a memory is listed");
    }
    log!("{ALL_CASE}: after the reboot, memory_list shows no memory");
    let undo = shell("undo")?;
    log!("{ALL_CASE}: \"undo\" answered {:?}", undo.trim_end());
    let listed = expect(LIST, "ok ")?;
    let back = |text: &str| ALL.iter().any(|(_, words)| text.contains(words));
    if listed.trim_end() != NOTHING || back(&listed) || back(&undo) {
        return Err("mem-volume-all: undo after the reboot brought a memory back");
    }
    log!("{ALL_CASE}: undo after the reboot brought back none of the 3 memories");
    Ok(())
}
