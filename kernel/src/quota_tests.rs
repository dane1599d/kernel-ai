//! `test=agent-quota` (row F5 of `docs/plans/agents-os.md`; ADR 0013 section
//! 2): the person's quota on an agent, held by llm on the agent's badge. The
//! mock model answers each line with its row (`xtask/src/mock_llm/acts.rs`).
//!
//! 1. [`LOWER`], the person's line, runs `agent_quota_set` with no ask: from
//!    no quota, any quota lowers it.
//! 2. A request on `goals`' badge (as its route carries it) is refused with
//!    `Over quota: goals used 0 tokens today`.
//! 3. [`RAISE`], typed in the Terminal's window, asks on `desktop`'s card with
//!    the call; `y` sets it, and `goals`' next request is taken.
//! 4. `undo` puts the 0 back: `goals` is refused again.
//! 5. [`LIST`] runs `agent_list`, which shows `goals`' quota.

use crate::agent_desk_tests::{START, TERM_TITLE, click, wait};
use crate::app_editor_files_tests::shell;
use crate::claim_tests::{type_keys, type_text};
use crate::display::claim;
use crate::ipc::{self, Extra};
use crate::{ask_box, hpet, input, log, process, terminal, threads};
use alloc::string::String;
use kabi::handle::agent::GOALS;

const CASE: &str = "agent-quota";
/// The terminal's window, which the person types the raise in.
pub const APPS: &str = "term uses=desktop caps=call+term pages=4096 stack_pages=512";
/// `goals`, planned so [`LIST`] shows it and never started: this case asks llm
/// in its place.
pub const GOALS_LINE: &str = "goals caps=call uses=llm+shell agent=goals pages=1024 stack_pages=64 burst_ms=10000 start=demand";
const LOWER: &str = "set the quota of goals to 0 tokens a day";
const RAISE: &str = "set the quota of goals to 50000 tokens a day";
const LIST: &str = "which agents are running";
/// llm's refusal, from the first request: goals has used nothing yet.
const OVER: &str = "err Over quota: goals used 0 tokens today";
/// The same after the raise, when the request it took may have been charged.
const OVER_SINCE: &str = "err Over quota: goals used ";
/// `y` down and up: a card's first arms it, the second answers it.
const YES: [u8; 2] = [0x15, 0x95];
/// Past the card's settle time, in which it takes no key (#864).
const SETTLE_MS: u64 = termcore::menu::SETTLE_MS + 300;
const KEY_MS: u64 = 1_000;
const MAX_YES: usize = 5;
const CALL_MS: u64 = 60_000;
const POLL_MS: u64 = 200;

/// `text` to llm on the route `goals`' badge is on.
fn as_goals(text: &str) -> Result<String, &'static str> {
    let deadline = hpet::nanos() + CALL_MS * 1_000_000;
    let extra = Extra {
        badge: GOALS,
        ..Extra::default()
    };
    let (reply, ..) = ipc::call_with("llm", text.as_bytes(), 0, deadline, || false, extra)
        .map_err(|_| "agent-quota: llm did not answer goals")?;
    Ok(String::from_utf8_lossy(&reply).into_owned())
}

/// `goals` asks llm for an answer: what llm says, and the job stopped if it
/// was taken.
fn goals_asks() -> Result<String, &'static str> {
    let said = as_goals("agent-start ask hi")?;
    if let Some(ticket) = said.strip_prefix("ok ") {
        as_goals(&alloc::format!("agent-stop {ticket}"))?;
    }
    log!("{CASE}: goals' request was answered {said:?}");
    Ok(said)
}

/// The shell's answer to `line`, which must start with `want`.
fn expect(line: &str, want: &str) -> Result<String, &'static str> {
    let reply = shell(line)?;
    log!("{CASE}: {line:?} answered {:?}", reply.trim_end());
    match reply.starts_with(want) {
        true => Ok(reply),
        false => Err("agent-quota: a line got the wrong answer"),
    }
}

/// The card's question, once it shows.
fn card() -> Result<String, &'static str> {
    for _ in 0..CALL_MS / POLL_MS {
        if ask_box::shown() {
            return Ok(ask_box::question().unwrap_or_default());
        }
        threads::sleep_ms(POLL_MS);
    }
    log!("{CASE}: the card did not come: {}", terminal::card_state());
    Err("agent-quota: the raise did not ask on the card")
}

/// `y` on the card, past its settle time, until it goes.
fn yes() -> Result<(), &'static str> {
    threads::sleep_ms(SETTLE_MS);
    for _ in 0..MAX_YES {
        type_keys(&YES);
        threads::sleep_ms(KEY_MS);
        type_keys(&YES);
        threads::sleep_ms(KEY_MS);
        if !ask_box::shown() {
            return Ok(());
        }
    }
    Err("agent-quota: y on the card did not answer it")
}

pub fn check() -> Result<(), &'static str> {
    threads::spawn("terminal", terminal::run, 0)?;
    wait(CASE, "desktop and term", || {
        claim::showing() && ask_box::alive() && !process::named("term").is_empty()
    })?;
    expect(LOWER, "ok goals may use 0 tokens a day")?;
    if goals_asks()? != OVER {
        return Err("agent-quota: goals was not refused over its quota");
    }
    log!("{CASE}: the lowering ran, and goals is refused over quota by name");
    // term opens its window with its first call.
    threads::sleep_ms(3_000);
    let mut at = START;
    click(&mut at, TERM_TITLE);
    wait(
        CASE,
        "desktop to lend the keys to the terminal",
        input::leased,
    )?;
    type_text(RAISE);
    type_text("\n");
    let asked = card()?;
    if !asked.contains("agent_quota_set(\"goals\", 50000)") {
        log!("{CASE}: the card asked {asked:?}");
        return Err("agent-quota: the card did not show the raise's call");
    }
    if goals_asks()? != OVER {
        return Err("agent-quota: the raise took before its yes");
    }
    log!("{CASE}: the raise asks on the card, and nothing changed before y");
    yes()?;
    // The yes reaches llm after the card goes: goals is taken once it has.
    wait(CASE, "the raise to reach llm", || {
        goals_asks().is_ok_and(|said| said.starts_with("ok "))
    })?;
    log!("{CASE}: y on the card raised goals' quota, and its request was taken");
    expect("undo", "ok Undone:")?;
    if !goals_asks()?.starts_with(OVER_SINCE) {
        return Err("agent-quota: undo did not put the 0 back");
    }
    log!("{CASE}: undo put goals' quota back to 0");
    let listed = expect(LIST, "ok ")?;
    if !(listed.contains("goals (background): ")
        && listed.contains(" tokens today, 0 tokens a day"))
    {
        return Err("agent-quota: agent_list does not show goals' quota");
    }
    log!(
        "agent-quota: a lowering ran and refused goals over quota by name, a raise asked on the card, undo put it back, and agent_list shows it"
    );
    Ok(())
}
