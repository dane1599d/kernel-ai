//! `agent-mirror-install` (P4b's follow-up): an agent the online catalogue
//! offers installs as the image's does. `pkg` lists xtask's HTTPS mock's
//! signed repository (`step=online-agent`), fetches each agent's target once
//! by its signed length and SHA-256, reads it as hostile, and holds what
//! passes; then it has no way to the repository, and an install takes the
//! held bytes (`pkgrepo::mirror_agents`). xtask's half checks `pkg`'s lines:
//! agentbad's manifest and agentflip's bytes are refused by name at the
//! listing, and agentnet installs from the bytes held since.
//!
//! 0. Once the listing is done, `pkg` holds no `NetDest`: no way to the
//!    repository is left for an install to take.
//! 1. Neither refused agent installs: `install agentbad` and `install
//!    agentflip` find no offer, and are answered as no package of that name.
//! 2. `install agentwide` is refused before any card: its manifest's network
//!    is wider than its plan line's `netdest=`.
//! 3. `install agentnet`, typed in the Terminal, asks on desktop's card, which
//!    says it is from the online catalogue and names the network's host; its
//!    Deny installs nothing.
//! 4. Typed again, its Allow installs it, and it runs holding one `NetDest`,
//!    its manifest's; its `process_stop` asks on the card.

use crate::agent_desk_tests::{START, TERM_TITLE, click, wait};
use crate::app_editor_files_tests::shell;
use crate::claim_tests::{type_keys, type_text};
use crate::display::claim;
use crate::{ask_box, handle, input, log, process, terminal, threads};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use kabi::handle::Kind;

const CASE: &str = "agent-mirror-install";
/// The agent that installs: its manifest's network is within its line's.
const NAME: &str = "agentnet";
/// Its line: a package's comphost, as agent-pkg-install's, whose
/// `netdest=` holds the manifest's `hosts:kai.test`.
const NET_AGENT: &str = "agentnet program=comphost caps=serve+component+call uses=llm+shell start=pkg agent=pkg netdest=proto:tcp,ports:443,hosts:kai.test net_mib=64 pages=8192 stack_pages=512 burst_ms=20000 agent";
/// agentwide's line holds `hosts:kai.test`; its manifest asks for
/// `hosts:example.org`.
const WIDE_AGENT: &str = "agentwide program=comphost caps=serve+component+call uses=llm+shell start=pkg agent=pkg netdest=proto:tcp,ports:443,hosts:kai.test net_mib=64 pages=8192 stack_pages=512 burst_ms=20000 agent";
/// The process the agent's effect stops, as in agent-pkg-install.
const TARGET: &str = "build-3 program=spinner pages=64 idle=1 unsupervised";
/// The host the card must name: the manifest's network, in full.
const HOST: &str = "kai.test";
/// Where the card must say the agent comes from.
const FROM: &str = "from the online catalogue";
const ROW: &str = "process_stop";
const YES: [u8; 2] = [0x15, 0x95];
const NO: [u8; 2] = [0x31, 0xB1];
/// Past the card's settle time, in which it takes no key (#864).
const SETTLE_MS: u64 = termcore::menu::SETTLE_MS + 300;
const KEY_MS: u64 = 1_000;
const MAX_KEYS: usize = 5;
/// An install checks and switches before the agent starts.
const UP_MS: u64 = 180_000;
const POLL_MS: u64 = 200;
/// Time for a run that should not happen to show.
const QUIET_MS: u64 = 10_000;

/// `pkg` on the shipped line's `/system/pkg` and routes, with the online
/// case's `NetDest` for the mock's three hosts and its heap for TLS, and the
/// rest as agent-pkg-install's.
pub fn plan() -> String {
    format!(
        "{}\n\
         pkg dir=pkg bootfiles=pkgrepo caps=call+serve uses=supervisor pages=4096 stack_pages=128 step=online-agent online=test netdest=proto:tcp,ports:443,hosts:{}\n\
         {}\n{}\n{}\n{}\n{}\n{NET_AGENT}\n{WIDE_AGENT}\n{TARGET}",
        kabi::plan::FS,
        crate::pkg_tests::ONLINE_HOSTS,
        crate::llm::plan_line(),
        kabi::plan::CC,
        kabi::plan::system::DESKTOP_PKG,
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

/// The card's question once it shows, which must name each of `want`.
fn card(want: &[&str]) -> Result<String, &'static str> {
    if !until(UP_MS, ask_box::shown) {
        log!("{CASE}: no card came: {}", terminal::card_state());
        return Err("agent-mirror-install: the card did not come");
    }
    let asked = ask_box::question().unwrap_or_default();
    log!("{CASE}: the card asks {asked:?}");
    match want.iter().all(|w| asked.contains(w)) {
        true => Ok(asked),
        false => Err("agent-mirror-install: the card asks about something else"),
    }
}

/// `key` on the card, past its settle time, until the question it answers
/// goes.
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
    Err("agent-mirror-install: the card took no answer")
}

/// The shell's answer to `line`, logged; never `ok`, and naming `want`.
fn refused(line: &str, want: &str) -> Result<(), &'static str> {
    let reply = shell(line)?;
    log!("{CASE}: {line:?} answered {:?}", reply.trim_end());
    match !reply.starts_with("ok") && reply.contains(want) {
        true => Ok(()),
        false => Err("agent-mirror-install: a refused agent's install got another answer"),
    }
}

/// How many `NetDest` handles `name`'s one live process holds.
fn netdests(name: &str) -> Result<usize, &'static str> {
    let running = process::named(name);
    let [(pid, _)] = running.as_slice() else {
        return Err("agent-mirror-install: not one process of that name");
    };
    let slot = process::slot_of_pid(*pid).ok_or("agent-mirror-install: the process has no slot")?;
    let held: Vec<()> = handle::with(slot, |h| {
        h.table
            .iter()
            .filter(|(_, e)| e.kind == Kind::NetDest)
            .map(|_| ())
            .collect()
    })
    .map_err(|_| "agent-mirror-install: the process has no handle table")?;
    Ok(held.len())
}

pub fn check() -> Result<(), &'static str> {
    crate::pkg_tests::wait_for("case/online-agent.done")
        .map_err(|()| "agent-mirror-install: pkg did not list the online catalogue")?;
    if netdests("pkg")? != 0 {
        return Err("agent-mirror-install: pkg kept its NetDest after the listing");
    }
    log!("{CASE}: pkg holds no NetDest after the listing");
    threads::spawn("terminal", terminal::run, 0)?;
    wait(CASE, "desktop and term", || {
        claim::showing() && ask_box::alive() && running("term")
    })?;
    // term opens its window with its first call.
    threads::sleep_ms(3_000);
    let mut at = START;

    for name in ["agentbad", "agentflip"] {
        refused(&format!("install {name}"), &format!("package named {name}"))?;
        if until(QUIET_MS, || running(name)) {
            return Err("agent-mirror-install: a refused agent runs");
        }
    }
    log!("{CASE}: neither agent refused at the listing installs");
    refused("install agentwide", "wider than its plan line")?;
    log!("{CASE}: agentwide's wider network is refused before any card");

    let install = format!("install {NAME}");
    typed(&mut at, &install)?;
    card(&[NAME, FROM, HOST])?;
    answer(&NO)?;
    if until(QUIET_MS, || running(NAME)) {
        return Err("agent-mirror-install: the Deny installed the agent");
    }
    log!("{CASE}: the card named {HOST}, and its Deny installed nothing");

    typed(&mut at, &install)?;
    card(&[NAME, FROM, HOST])?;
    answer(&YES)?;
    if !until(UP_MS, || running(NAME)) {
        return Err("agent-mirror-install: the Allow did not start the agent");
    }
    if netdests(NAME)? != 1 {
        return Err("agent-mirror-install: the agent holds not one NetDest");
    }
    card(&[ROW])?;
    log!("{CASE}: the Allow installed {NAME}; it runs with its one NetDest, and its {ROW} asks");
    answer(&NO)?;
    Ok(())
}
