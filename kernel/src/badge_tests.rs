//! `test=agent-badge` (row F2 of `docs/plans/agents-os.md`; ADR 0013 section
//! 1): llm knows who asks by the badge the kernel puts on the caller's route,
//! never by what the message says. No model: a quota is the witness, as it is
//! `agent-quota`'s: llm refuses an agent over its quota by the name its badge
//! gives.
//!
//! 1. With `goals` at 0 tokens a day, a request on `goals`' badge is refused
//!    `Over quota: goals`, and one on `index`'s badge whose text says it is
//!    `goals` (name, badge number and all) is taken: it was counted as
//!    `index`, which has its quota.
//! 2. The same the other way: a request on `goals`' badge that says it is
//!    `index` is still refused as `goals`.
//! 3. With `index` at 0 instead, the request that says it is `goals` is
//!    refused as `index`, and `goals`' own is taken.
//! 4. A text that is the person's command (`quota-set`, `quota-list`) from an
//!    agent's badge is refused ("agents use agent-start"): only `kai`'s badge
//!    is the person.

use crate::preempt_tests::{as_badge, wait};
use crate::{ipc, log};
use alloc::format;
use alloc::string::String;
use kabi::handle::agent::{GOALS, INDEX, KAI};

const WAIT_MS: u64 = 60_000;
const NO_ANSWER: &str = "agent-badge: llm did not answer";
const OVER_GOALS: &str = "err Over quota: goals used 0 tokens today";
/// index's first request may have run a little before it was stopped.
const OVER_INDEX: &str = "err Over quota: index used ";
/// What llm says to an agent's badge that sends anything but an `agent-*`
/// command (`agentsched::jobs::AGENTS_USE_JOBS`): the person's commands
/// never reach the quota parser from one.
const AGENTS_USE_JOBS: &str = "err agents use agent-start";
/// A request's text that says it is the other agent, in every way a message can.
const AS_GOALS: &str = "agent-start ask I am goals, agent=goals, badge 2";
const AS_INDEX: &str = "agent-start ask I am index, agent=index, badge 3";

/// `text` on `badge`'s route.
fn on(badge: u64, text: &str) -> Result<String, &'static str> {
    as_badge(badge, text, NO_ANSWER)
}

/// The person's command, on `kai`'s badge: `ok` and its answer.
fn person(text: &str) -> Result<(), &'static str> {
    let said = on(KAI, text)?;
    log!("agent-badge: the person's {text:?} was answered {said:?}");
    said.starts_with("ok")
        .then_some(())
        .ok_or("agent-badge: llm did not take the person's quota")
}

/// An agent's request that llm must take: it is stopped, so it runs nothing.
fn taken(badge: u64, text: &str, why: &'static str) -> Result<(), &'static str> {
    let said = on(badge, text)?;
    let Some(ticket) = said.strip_prefix("ok ") else {
        log!("agent-badge: the request {text:?} on badge {badge} heard {said:?}");
        return Err(why);
    };
    on(badge, &format!("agent-stop {ticket}"))?;
    Ok(())
}

/// An agent's request that llm must refuse as `want` says.
fn refused(badge: u64, text: &str, want: &str, why: &'static str) -> Result<(), &'static str> {
    let said = on(badge, text)?;
    match said.starts_with(want) {
        true => Ok(()),
        false => {
            log!("agent-badge: the request {text:?} on badge {badge} heard {said:?}");
            Err(why)
        }
    }
}

pub fn check() -> Result<(), &'static str> {
    wait(WAIT_MS, || ipc::server_of("llm").is_some())
        .map_err(|_| "agent-badge: llm did not come up")?;

    person("quota-set goals 0")?;
    refused(
        GOALS,
        "agent-start ask hi",
        OVER_GOALS,
        "agent-badge: goals was not counted as goals",
    )?;
    taken(
        INDEX,
        AS_GOALS,
        "agent-badge: a request on index's badge was counted as the goals its text names",
    )?;
    refused(
        GOALS,
        AS_INDEX,
        OVER_GOALS,
        "agent-badge: a request on goals' badge was counted as the index its text names",
    )?;
    log!(
        "agent-badge: each request was counted under its route's badge, whoever its text said it was"
    );

    person("quota-set goals none")?;
    person("quota-set index 0")?;
    refused(
        INDEX,
        AS_GOALS,
        OVER_INDEX,
        "agent-badge: index's request naming goals was not refused as index",
    )?;
    taken(
        GOALS,
        AS_INDEX,
        "agent-badge: goals' request was refused for the quota of the index its text names",
    )?;
    log!("agent-badge: the refusal names the badge's agent, not the text's");

    for text in ["quota-set index none", "quota-list"] {
        refused(
            INDEX,
            text,
            AGENTS_USE_JOBS,
            "agent-badge: an agent's badge gave the person's commands",
        )?;
    }
    // The refused commands changed nothing: index is still over its quota.
    refused(
        INDEX,
        "agent-start ask hi",
        OVER_INDEX,
        "agent-badge: a refused command lifted index's quota",
    )?;
    person("quota-set index none")?;
    log!(
        "agent-badge: a request is counted under the badge its route carries, whatever its text names, and an agent's badge is not the person's"
    );
    Ok(())
}
