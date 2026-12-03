//! `test=agent-preempt` (row F3 of `docs/plans/agents-os.md`; ADR 0013 section
//! 2): the person's request preempts a background agent's answer in the middle,
//! is answered first, and the agent's answer is the one it gets alone.
//!
//! The model is `local-ask`'s, on the `kai-model` disk, so llm runs it in
//! quanta, with no server. The case is the background agent: it calls llm with
//! `goals`' badge, as the route on a plan line `agent=goals` would carry, and
//! asks `hi` (`agent-start ask hi`). The boot's `llm.agent_quantum_ms` makes
//! each token of an agent's answer wait, so the person's line comes while it is
//! under way.
//!
//! 1. The harness types `ask hi` at the terminal. It takes the script slot the
//!    agent's answer was in, is answered while the agent's job waits, and the
//!    agent's answer starts again from its prompt ("its slot was taken").
//! 2. Midway through that, the case sends llm `new`, the person's too, which
//!    leaves the script slot alone: the agent's answer gives way again and
//!    carries on from where it was, in its slot.
//! 3. The agent's answer, taken with `agent-take`, has the FNV-1a hash xtask put
//!    on the command line (`local_golden=`): the host engine's answer to `hi`
//!    alone, which the typed `ask hi` must show too.
//!
//! `test=agent-spill` (row F4) is the same with no RAM pool
//! (`llm.agent_pool_mib=0`) and a `kai-cache` disk: the agent's answer is
//! spilled as it gives way, the typed `ask hi` takes its slot, and the answer
//! comes back from the spill region, exactly, with no `new` between.
//!
//! `test=agent-classes` (F4's follow-up) has no person's line: `index`'s ask,
//! embedding work, is under way when `goals`, background work, starts one.
//! index's run gives way at the step's end that sees it, goals' answer comes
//! first, and index's then comes too; each has the golden hash, its answer alone.

use crate::ipc::{self, Extra};
use crate::{hpet, llm, local_tests, log, model, terminal, threads};
use alloc::string::String;
use kabi::handle::agent::{GOALS, INDEX};
use kabi::model::fnv1a;

/// Which case runs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Case {
    Preempt,
    Spill,
}
/// How long the services get to come up and warm, and the agent's answer to
/// come.
const WAIT_MS: u64 = 120_000;
/// Time for the agent's answer to be under way: its prompt is computed at once,
/// and each token waits the boot's `llm.agent_quantum_ms` (1 s), so it has a few
/// tokens of its 23.
const UNDER_WAY_MS: u64 = 5_000;
const CALL_MS: u64 = 10_000;
/// The pid the case's calls come from: one run of the agent.
const AGENT_PID: u64 = 0;

/// `text` to llm on the route `goals`' badge is on.
fn as_agent(text: &str) -> Result<String, &'static str> {
    as_badge(GOALS, text, "agent-preempt: llm did not answer the agent")
}

/// `text` to llm on the route agent `badge` is on; `why` if llm does not answer.
pub(crate) fn as_badge(badge: u64, text: &str, why: &'static str) -> Result<String, &'static str> {
    let deadline = hpet::nanos() + CALL_MS * 1_000_000;
    let extra = Extra {
        badge,
        ..Extra::default()
    };
    let (reply, ..) = ipc::call_with("llm", text.as_bytes(), AGENT_PID, deadline, || false, extra)
        .map_err(|_| why)?;
    Ok(String::from_utf8_lossy(&reply).into_owned())
}

/// Whether the agent's answer is still to come.
fn pending(ticket: &str) -> Result<bool, &'static str> {
    Ok(as_agent(&alloc::format!("agent-take {ticket}"))? == "pending")
}

/// Polls `done` every 10 ms for up to `ms`.
pub(crate) fn wait(ms: u64, mut done: impl FnMut() -> bool) -> Result<(), ()> {
    let deadline = hpet::nanos() + ms * 1_000_000;
    while !done() {
        if hpet::nanos() >= deadline {
            return Err(());
        }
        threads::sleep_ms(10);
    }
    Ok(())
}

pub fn check(cmdline: &str) -> Result<(), &'static str> {
    run(Case::Preempt, cmdline)
}

pub fn check_spill(cmdline: &str) -> Result<(), &'static str> {
    // The steps' failures name agent-preempt, whose steps these are: said
    // here as this case's, once, as it fails.
    run(Case::Spill, cmdline).map_err(|why| {
        let why = why.strip_prefix("agent-preempt").unwrap_or(why);
        &*alloc::format!("agent-spill{why}").leak()
    })
}

fn run(case: Case, cmdline: &str) -> Result<(), &'static str> {
    let name = match case {
        Case::Preempt => "agent-preempt",
        Case::Spill => "agent-spill",
    };
    if llm::target().is_some() {
        return Err("agent-preempt: the boot names an LLM server; this case runs without one");
    }
    let golden = local_tests::golden(cmdline)
        .ok_or("agent-preempt: the command line has no local_golden=")?;
    if model::get().is_none() {
        return Err("agent-preempt: the kai-model disk was not loaded");
    }
    wait(WAIT_MS, || {
        ipc::server_of("llm").is_some() && ipc::server_of("shell").is_some() && llm::warm()
    })
    .map_err(|_| "agent-preempt: llm and the shell did not come up warm")?;
    let health = llm::health().map_err(|_| "agent-preempt: llm's health failed")?;
    log!("{name}: health: {health}");
    threads::spawn("terminal", terminal::run, 0)
        .map_err(|_| "agent-preempt: cannot start the terminal")?;
    let started = as_agent("agent-start ask hi")?;
    let ticket = started
        .strip_prefix("ok ")
        .ok_or("agent-preempt: llm did not take the agent's ask")?;
    log!("{name}: goals started an ask");
    threads::sleep_ms(UNDER_WAY_MS);
    if !pending(ticket)? {
        return Err("agent-preempt: the agent's answer came before the person's line");
    }
    let shown = terminal::replies_shown();
    log!("{name}: ready for keys");
    wait(WAIT_MS, || terminal::replies_shown() > shown)
        .map_err(|_| "agent-preempt: the typed line was never answered")?;
    if !pending(ticket)? {
        return Err("agent-preempt: the agent's answer came before the typed line's");
    }
    log!("{name}: the typed line was answered first; the agent's answer waits");
    if case == Case::Preempt {
        threads::sleep_ms(UNDER_WAY_MS);
        if !pending(ticket)? {
            return Err("agent-preempt: the agent's answer came before the person's new");
        }
        // The person's `new` empties their conversation: the act slot's, which
        // llm computes again, never the script slot.
        ipc::call("llm", b"new", CALL_MS).map_err(|_| "agent-preempt: llm did not answer new")?;
        log!("{name}: new was answered while the agent's answer waits");
    }
    let take = alloc::format!("agent-take {ticket}");
    let mut reply = String::new();
    wait(WAIT_MS, || {
        reply = as_agent(&take).unwrap_or_default();
        reply != "pending"
    })
    .map_err(|_| "agent-preempt: the agent's answer never came")?;
    // `used <n> ok <answer>`: what llm charged the agent, then its answer.
    let answer = reply
        .split_once(" ok ")
        .filter(|(used, _)| used.starts_with("used "))
        .map(|(_, answer)| answer)
        .ok_or("agent-preempt: the agent's job did not answer")?;
    if fnv1a(answer.as_bytes()) != golden {
        log!("{name}: the agent got: {reply}");
        return Err("agent-preempt: the agent's answer is not its answer alone");
    }
    log!("{name}: the agent's answer equals its answer alone, after the person's line came first");
    Ok(())
}

/// `test=agent-classes`: see the module's docs.
pub fn check_classes(cmdline: &str) -> Result<(), &'static str> {
    if llm::target().is_some() {
        return Err("agent-classes: the boot names an LLM server; this case runs without one");
    }
    let golden = local_tests::golden(cmdline)
        .ok_or("agent-classes: the command line has no local_golden=")?;
    if model::get().is_none() {
        return Err("agent-classes: the kai-model disk was not loaded");
    }
    wait(WAIT_MS, || ipc::server_of("llm").is_some() && llm::warm())
        .map_err(|_| "agent-classes: llm did not come up warm")?;
    // The model's health line, which xtask looks for on every model disk's boot.
    let health = llm::health().map_err(|_| "agent-classes: llm's health failed")?;
    log!("agent-classes: health: {health}");
    let index = start_ask(INDEX)?;
    log!("agent-classes: index started an ask");
    threads::sleep_ms(UNDER_WAY_MS);
    if taken(INDEX, &index)?.is_some() {
        return Err("agent-classes: index's answer came before goals' ask");
    }
    let goals = start_ask(GOALS)?;
    log!("agent-classes: goals started an ask while index's was under way");
    let mut first = None;
    wait(WAIT_MS, || {
        first = taken(GOALS, &goals).ok().flatten();
        first.is_some()
    })
    .map_err(|_| "agent-classes: goals' answer never came")?;
    if taken(INDEX, &index)?.is_some() {
        return Err("agent-classes: index's answer came before goals'");
    }
    log!("agent-classes: goals' answer came first; index's waits");
    let mut second = None;
    wait(WAIT_MS, || {
        second = taken(INDEX, &index).ok().flatten();
        second.is_some()
    })
    .map_err(|_| "agent-classes: index's answer never came")?;
    for (name, reply) in [("goals", first), ("index", second)] {
        let reply = reply.unwrap_or_default();
        // `used <n> ok <answer>`: what llm charged the agent, then its answer.
        let answer = reply
            .split_once(" ok ")
            .filter(|(used, _)| used.starts_with("used "))
            .map(|(_, answer)| answer)
            .ok_or("agent-classes: a job did not answer")?;
        if fnv1a(answer.as_bytes()) != golden {
            log!("agent-classes: {name} got: {reply}");
            return Err("agent-classes: an answer is not its answer alone");
        }
        // As the terminal shows an answer: xtask holds every boot of this
        // disk to the golden answer's exact line.
        log!("= {answer}");
    }
    log!("agent-classes: both answers equal their answer alone; the background's came first");
    Ok(())
}

/// `agent-classes`' words when llm does not answer an agent's call.
const NO_ANSWER: &str = "agent-classes: llm did not answer an agent";

/// `ask hi` as agent `badge`: its ticket.
fn start_ask(badge: u64) -> Result<String, &'static str> {
    let started = as_badge(badge, "agent-start ask hi", NO_ANSWER)?;
    started
        .strip_prefix("ok ")
        .map(String::from)
        .ok_or("agent-classes: llm did not take an agent's ask")
}

/// Agent `badge`'s reply for `ticket`, once it is no longer pending.
fn taken(badge: u64, ticket: &str) -> Result<Option<String>, &'static str> {
    let reply = as_badge(badge, &alloc::format!("agent-take {ticket}"), NO_ANSWER)?;
    Ok((reply != "pending").then_some(reply))
}
