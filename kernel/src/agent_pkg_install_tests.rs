//! `agent-pkg-install` (row P4d; ADR 0013 §§3 and 6): an agent the image's
//! repository offers installs only on the person's Allow, under a badge
//! never used before, and a remove or an undo stops it at the door and in
//! `pkg` and drops what it was waiting on.
//!
//! The plan is `fs`, `pkg` on the test image's repository (which offers
//! `agentask`, `xtask`'s `pkgrepo::agents`), llm, `cc`, `desktop` with its
//! route to `pkg` for Start's catalogue, the shell
//! with routes to `desktop` and `pkg`, the Terminal's window, the agent's
//! line (`agent=pkg`), and `build-3`, the process its effect stops, so the
//! shell finds it and asks. In order:
//!
//! 1. `install agentask`, typed in the Terminal, asks on desktop's card; `n`
//!    installs nothing, and nothing runs.
//! 2. Typed again, `y` installs it as badge 5 and it runs. Its one effect,
//!    `process_stop`, which its manifest holds, asks on the card and waits.
//! 3. `undo` takes the install back: the agent stops, and its ask is dropped.
//! 4. Typed again, `y` installs it as badge 6, not 5 again; its effect asks.
//! 5. `remove agentask` stops it, and drops its ask.
//! 6. `undo` brings the same package back as badge 7, and it runs.
//! 7. Its ask is denied on the card. A Super tap opens Start (and ends the
//!    Terminal's lease on the keys); its name searched, the row after Ask
//!    Kai is the installed agent's (P4d-2), and Enter on it sends `remove
//!    agentask`, which asks on the card first (r265): its Allow stops it.
//!
//! The badges are in the shell's audit lines (xtask's case). Each drop is
//! proved from the shell (r252): its `log` holds one more of agentask's asks
//! let go after each stop, and the card's `y` on it runs nothing: `build-3`
//! still runs. The typed `undo` or `remove` lets the card's question go
//! before the retire does, as any line typed in the console does
//! (`shellcore`'s `deskask`), so the entry says `discarded: another line came
//! first`; an ask the retire finds still waiting says `dropped: the agent was
//! retired`. Either counts (#1913's second CI run).

use crate::agent_desk_tests::{START, TERM_TITLE, click, wait};
use crate::app_editor_files_tests::shell;
use crate::claim_tests::{type_keys, type_text};
use crate::display::claim;
use crate::{ask_box, input, log, process, terminal, threads};
use alloc::format;
use alloc::string::String;

const CASE: &str = "agent-pkg-install";
/// `desktop` as the shipped plan has it with `pkg`: the card, and Start's
/// route to `pkg`, which `uses=` takes the `call` capability for.
const DESK: &str = kabi::plan::system::DESKTOP_PKG;
/// A Super tap: Left Super down and up. Under the Terminal's lease it
/// still reaches `desktop`, which opens Start; Ctrl+Space would not.
const SUPER: [u8; 4] = [0xE0, 0x5B, 0xE0, 0xDB];
/// Down, pressed and let go: from Ask Kai to the agent's row.
const DOWN: [u8; 4] = [0xE0, 0x50, 0xE0, 0xD0];
const ENTER: [u8; 2] = [0x1C, 0x9C];
/// Time for `desktop` to take each key in.
const STEP_MS: u64 = 400;
/// The call the remove's card names.
const REMOVE_CALL: &str = "pkg_remove(\"agentask\")";
/// The agent's plan line, agent-pkg-run's: a package's comphost, its badge
/// given at run. comphost's agent mode needs both routes, `llm` and the
/// shell, whether or not the agent prompts; the burst covers its compile of
/// the component at start.
pub const AGENT: &str = "agentask program=comphost caps=serve+component+call uses=llm+shell start=pkg agent=pkg pages=8192 stack_pages=512 burst_ms=20000 agent";
/// The process agentask's effect stops (`apps/agent-fixture`'s ARGS): a
/// process, not a service, so the effect is the `process_stop` its manifest
/// holds. Without it the shell asks the agent which one it meant, and no
/// card comes (#1913's first CI run).
const TARGET: &str = "build-3 program=spinner pages=64 idle=1 unsupervised";
const NAME: &str = "agentask";
const INSTALL: &str = "install agentask";
/// The row the agent's one effect asks for (`apps/agent-fixture`).
const ROW: &str = "process_stop";
/// `y` and `n`, down and up: a card's first press arms it, the second
/// answers it.
const YES: [u8; 2] = [0x15, 0x95];
const NO: [u8; 2] = [0x31, 0xB1];
/// Past the card's settle time, in which it takes no key (#864).
const SETTLE_MS: u64 = termcore::menu::SETTLE_MS + 300;
const KEY_MS: u64 = 1_000;
const MAX_KEYS: usize = 5;
/// An install fetches, checks and switches before the agent starts.
const UP_MS: u64 = 180_000;
const POLL_MS: u64 = 200;
/// Time for a run that should not happen to show.
const QUIET_MS: u64 = 10_000;

pub fn plan() -> String {
    format!(
        "{}\n{}\n{}\n{}\n{}\n{}\n{}\n{AGENT}\n{TARGET}",
        kabi::plan::FS,
        kabi::plan::system::PKG,
        crate::llm::plan_line(),
        kabi::plan::CC,
        DESK,
        kabi::plan::with_updated(kabi::plan::SHELL_DESK_BUILD, kabi::plan::ON_DEMAND),
        crate::quota_tests::APPS,
    )
}

/// Whether a process named `name` is live.
fn running(name: &str) -> bool {
    !process::named(name).is_empty()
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

/// `line` typed in the Terminal's window, which gets the keys first.
fn typed(at: &mut (i32, i32), line: &str) -> Result<(), &'static str> {
    click(at, TERM_TITLE);
    wait(
        CASE,
        "desktop to lend the keys to the terminal",
        input::leased,
    )?;
    type_text(line);
    type_text("\n");
    Ok(())
}

/// The card's question once it shows, which must name `want`.
fn card(want: &str) -> Result<String, &'static str> {
    if !until(UP_MS, ask_box::shown) {
        log!("{CASE}: no card came: {}", terminal::card_state());
        return Err("agent-pkg-install: the card did not come");
    }
    let asked = ask_box::question().unwrap_or_default();
    log!("{CASE}: the card asks {asked:?}");
    match asked.contains(want) {
        true => Ok(asked),
        false => Err("agent-pkg-install: the card asks about something else"),
    }
}

/// `key` on the card, past its settle time, until the question it answers
/// goes. It stops the moment that question is gone, so no further press
/// reaches a card that came up after it (agentask's own ask) (r252).
fn answer(key: &[u8; 2]) -> Result<(), &'static str> {
    let asked = ask_box::question();
    let gone = || !ask_box::shown() || ask_box::question() != asked;
    threads::sleep_ms(SETTLE_MS);
    for _ in 0..MAX_KEYS {
        for _ in 0..2 {
            type_keys(key);
            if until(KEY_MS, gone) {
                return Ok(());
            }
        }
    }
    Err("agent-pkg-install: the card took no answer")
}

/// The outcomes of an ask let go unrun: by a line typed in the console, or
/// by the retire.
const LET_GO: [&str; 2] = [
    "discarded: another line came first",
    "dropped: the agent was retired",
];

/// How many of agentask's asks the shell's log holds as let go unrun.
fn dropped() -> Result<usize, &'static str> {
    let log = shell("log")?;
    let theirs = |l: &&str| l.contains("[agentask]") && LET_GO.iter().any(|o| l.contains(o));
    Ok(log.lines().filter(theirs).count())
}

/// Whether the shell's log holds a made install of agentask.
fn installs_logged() -> Result<bool, &'static str> {
    let log = shell("log")?;
    Ok(log.lines().any(|l| l.contains("install agentask: ran")))
}

/// The shell's answer to `line`, which must start with `want`.
fn expect(line: &str, want: &str) -> Result<String, &'static str> {
    let reply = shell(line)?;
    log!("{CASE}: {line:?} answered {:?}", reply.trim_end());
    match reply.starts_with(want) {
        true => Ok(reply),
        false => Err("agent-pkg-install: a line got the wrong answer"),
    }
}

/// The install typed and allowed: the agent runs, and its effect asks.
fn install(at: &mut (i32, i32)) -> Result<(), &'static str> {
    typed(at, INSTALL)?;
    card(NAME)?;
    answer(&YES)?;
    if !until(UP_MS, || running(NAME)) {
        return Err("agent-pkg-install: the Allow did not start the agent");
    }
    card(ROW)?;
    Ok(())
}

/// The agent stopped, and its waiting ask dropped: the shell's log holds
/// `drops` of them now, and the card's `y` on it runs nothing.
fn stopped(what: &str, drops: usize) -> Result<(), &'static str> {
    if !until(UP_MS, || !running(NAME)) {
        log!("{CASE}: {NAME} still runs after {what}");
        return Err("agent-pkg-install: the agent still runs");
    }
    let held = dropped()?;
    if held != drops {
        log!("{CASE}: the shell's log holds {held} of {NAME}'s asks dropped, not {drops}");
        return Err("agent-pkg-install: the agent's ask was not dropped");
    }
    log!("{CASE}: after {what}, the shell's log holds {drops} of {NAME}'s asks dropped");
    // The dropped question stays on the card until answered: its y runs
    // nothing, so the process it would stop still runs.
    card(ROW)?;
    answer(&YES)?;
    if until(QUIET_MS, || !running("build-3")) {
        return Err("agent-pkg-install: the card's y on a dropped ask ran it");
    }
    log!("{CASE}: the card's y on the dropped ask ran nothing; build-3 still runs");
    Ok(())
}

pub fn check() -> Result<(), &'static str> {
    threads::spawn("terminal", terminal::run, 0)?;
    wait(CASE, "desktop and term", || {
        claim::showing() && ask_box::alive() && running("term")
    })?;
    // term opens its window with its first call.
    threads::sleep_ms(3_000);
    let mut at = START;

    typed(&mut at, INSTALL)?;
    card(NAME)?;
    answer(&NO)?;
    if until(QUIET_MS, || running(NAME)) || installs_logged()? {
        return Err("agent-pkg-install: the Deny installed the agent");
    }
    log!("{CASE}: the install asked on the card, and its Deny installed nothing");

    install(&mut at)?;
    log!("{CASE}: the Allow installed {NAME}; it runs, and its {ROW} asks on the card");
    expect("undo", "ok Undone:")?;
    stopped("the install's undo", 1)?;
    log!("{CASE}: undo took the install back: {NAME} stopped, and its ask was dropped");

    install(&mut at)?;
    log!("{CASE}: installed again on the Allow; it runs, and its {ROW} asks again");
    expect("remove agentask", "ok Removed agent agentask")?;
    stopped("the remove", 2)?;
    log!("{CASE}: remove stopped {NAME}, and its ask was dropped");

    expect("undo", "ok Undone:")?;
    if !until(UP_MS, || running(NAME)) {
        return Err("agent-pkg-install: the remove's undo did not run the agent");
    }
    log!(
        "{CASE}: a Deny installed nothing; an Allow ran {NAME}, undo took it back; another Allow ran it again, remove stopped it, and undo brought it back"
    );
    removed_from_start()
}

/// Step 7: agentask's ask denied, Start's All apps opened from the pane's
/// `apps` line, and Enter on the last row, agentask's under Agents, which
/// sends `remove agentask`: the shell asks on the card, and its Allow stops
/// the agent.
fn removed_from_start() -> Result<(), &'static str> {
    card(ROW)?;
    answer(&NO)?;
    type_keys(&SUPER);
    threads::sleep_ms(SETTLE_MS);
    type_text(NAME);
    threads::sleep_ms(STEP_MS * 3);
    type_keys(&DOWN);
    threads::sleep_ms(STEP_MS);
    type_keys(&ENTER);
    card(REMOVE_CALL)?;
    if !running(NAME) {
        return Err("agent-pkg-install: Start's Agents row removed the agent before its Allow");
    }
    log!("{CASE}: Start's Agents row asked on the card, and {NAME} still runs");
    answer(&YES)?;
    if !until(UP_MS, || !running(NAME)) {
        return Err("agent-pkg-install: Start's Agents row did not remove the agent");
    }
    log!("{CASE}: Start's Agents row removed {NAME}, and it stopped");
    Ok(())
}
