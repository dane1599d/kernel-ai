//! `test=agent-lease` (S3a; ADR 0013 section 4): llm's lease for the search
//! service's embedding, driven as `search` will drive it, on `index`'s badge,
//! with no model (a lease needs none: `search` runs the embedder itself).
//!
//! 1. Only embedding work takes a lease: `goals`' is refused.
//! 2. index's lease says `wait` until llm hands it out, then `go`.
//! 3. Two blocks' checks carry their 32 tokens each (the run line says 64), and
//!    `health` during the lease is what it is outside one.
//!    Then the check's cost: [`TIMED`] checks from a kernel thread, each a call
//!    to llm and its reply, timed against a block of the 0.6B embedder in the
//!    guest ([`BLOCK_NS`]). `search` will call from ring 3, which adds a
//!    syscall's entry and exit: this is the floor of what it pays. Over 1% of
//!    a block fails the case.
//! 4. goals' ask outranks it: llm takes the lease back (its run line says
//!    `outranked`), runs goals' job, and hands the lease out again.
//! 5. The person's request takes it back too: the next check says `wait`, for
//!    the hold that follows the person's request, then `go` again.
//! 6. A lease nobody checks for `LEASE_UNUSED_MS` ends: its next check hears
//!    `ended`, then the ticket is gone.
//! 7. A lease its holder stops is gone.

use crate::preempt_tests::{as_badge, wait};
use crate::{hpet, ipc, llm, log, threads};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use kabi::handle::agent::{GOALS, INDEX};

/// How long llm gets to come up, and a lease to be handed out.
const WAIT_MS: u64 = 60_000;
/// The checks timed.
const TIMED: usize = 200;
/// A block of `infer::PREFILL_TOKENS` (32) on Qwen3-Embedding-0.6B in the
/// guest: 96 tokens/s (S13-3, `docs/decisions.md`), about 333 ms.
const BLOCK_NS: u64 = 32 * 1_000_000_000 / 96;
/// Longer than `agentsched::jobs::LEASE_UNUSED_MS` (5 s), for llm's next look.
const SILENT_MS: u64 = 6_500;
const NO_ANSWER: &str = "agent-lease: llm did not answer index";
/// The most a check may take, in millionths of a block: 1%.
const MOST_PPM: u64 = 10_000;

fn index(text: &str) -> Result<String, &'static str> {
    as_badge(INDEX, text, NO_ANSWER)
}

/// Index's lease for `tokens`: its ticket.
fn take_lease(tokens: u32) -> Result<String, &'static str> {
    let started = index(&format!("agent-start lease {tokens}"))?;
    started
        .strip_prefix("ok ")
        .map(String::from)
        .ok_or("agent-lease: llm did not take index's lease")
}

fn check(ticket: &str) -> Result<String, &'static str> {
    check_with(ticket, 0)
}

/// A check carrying the `tokens` of the block before it.
fn check_with(ticket: &str, tokens: u32) -> Result<String, &'static str> {
    index(&format!("agent-lease {ticket} {tokens}"))
}

/// llm's `health` reply, as the panel and `updated` ask it.
fn health() -> Result<String, &'static str> {
    let reply = ipc::call("llm", b"health", 10_000)
        .map_err(|_| "agent-lease: llm did not answer health")?;
    Ok(String::from_utf8_lossy(&reply).into_owned())
}

/// Checks `ticket` every 10 ms until llm says `go`.
fn until_go(ticket: &str, why: &'static str) -> Result<(), &'static str> {
    let mut said = String::new();
    wait(WAIT_MS, || {
        said = check(ticket).unwrap_or_default();
        said != "wait"
    })
    .map_err(|_| why)?;
    if said != "go" {
        log!("agent-lease: index's check heard: {said}");
        return Err("agent-lease: a waiting lease was not handed out");
    }
    Ok(())
}

pub fn check_lease() -> Result<(), &'static str> {
    if llm::target().is_some() {
        return Err("agent-lease: the boot names an LLM server; this case runs without one");
    }
    wait(WAIT_MS, || ipc::server_of("llm").is_some())
        .map_err(|_| "agent-lease: llm did not come up")?;
    let refused = as_badge(GOALS, "agent-start lease 96", NO_ANSWER)?;
    if refused != "err only embedding work takes a lease" {
        log!("agent-lease: goals heard: {refused}");
        return Err("agent-lease: goals took a lease");
    }
    log!("agent-lease: goals may not take a lease");
    let outside = health()?;

    let ticket = take_lease(96)?;
    until_go(&ticket, "agent-lease: index's lease was never handed out")?;
    log!("agent-lease: index's lease was handed out");
    for _ in 0..2 {
        if check_with(&ticket, 32)? != "go" {
            return Err("agent-lease: a block's check was not go");
        }
    }
    let during = health()?;
    if during != outside {
        log!("agent-lease: health outside a lease: {outside}; during one: {during}");
        return Err("agent-lease: health during the lease is not health outside it");
    }
    log!("agent-lease: health during the lease is health outside it: {during}");

    let mut took = Vec::with_capacity(TIMED);
    for _ in 0..TIMED {
        let began = hpet::nanos();
        let said = check(&ticket)?;
        took.push(hpet::nanos() - began);
        if said != "go" {
            log!("agent-lease: a timed check heard: {said}");
            return Err("agent-lease: the lease was taken back while nothing came");
        }
    }
    took.sort_unstable();
    let median = took[TIMED / 2];
    let ppm = median * 1_000_000 / BLOCK_NS;
    log!(
        "agent-lease: a check from a kernel thread takes {median} ns (median of {TIMED}, at most {} ns): {ppm} ppm of a {} ms block",
        took[TIMED - 1],
        BLOCK_NS / 1_000_000
    );
    if ppm > MOST_PPM {
        return Err("agent-lease: a check takes over 1% of a block");
    }

    let goals = as_badge(GOALS, "agent-start ask hi", NO_ANSWER)?;
    let goals = goals
        .strip_prefix("ok ")
        .ok_or("agent-lease: llm did not take goals' ask")?;
    let take = format!("agent-take {goals}");
    wait(WAIT_MS, || {
        as_badge(GOALS, &take, NO_ANSWER).is_ok_and(|reply| reply != "pending")
    })
    .map_err(|_| "agent-lease: goals' job never ran")?;
    until_go(
        &ticket,
        "agent-lease: the lease was not handed out after goals' job",
    )?;
    log!("agent-lease: goals' job ran, and the lease was handed out again");

    // The person's `new`: the lease is taken back, and waits out the hold.
    ipc::call("llm", b"new", 10_000).map_err(|_| "agent-lease: llm did not answer new")?;
    let said = check(&ticket)?;
    if said != "wait" {
        log!("agent-lease: the check after the person's request heard: {said}");
        return Err("agent-lease: the lease went on past the person's request");
    }
    log!("agent-lease: the person's request took the lease back; the next check said wait");
    until_go(
        &ticket,
        "agent-lease: the lease was not handed out after the hold",
    )?;
    log!("agent-lease: handed out again after the person's hold");

    threads::sleep_ms(SILENT_MS);
    let said = check(&ticket)?;
    if said != "ended the lease went unused" || check(&ticket)? != "ended unknown ticket" {
        log!("agent-lease: the check after silence heard: {said}");
        return Err("agent-lease: a lease nobody checked did not end");
    }
    log!("agent-lease: a lease nobody checked ended");

    let ticket = take_lease(32)?;
    until_go(&ticket, "agent-lease: a second lease was never handed out")?;
    if index(&format!("agent-stop {ticket}"))? != "ok" || check(&ticket)? != "ended unknown ticket"
    {
        return Err("agent-lease: a stopped lease went on");
    }
    log!("agent-lease: a lease its holder stopped is gone");
    Ok(())
}
