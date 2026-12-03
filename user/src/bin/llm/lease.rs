//! llm's side of the search service's lease (S3a; `agentsched::jobs`'s
//! `lease`). The embedder runs in `search`, which holds no network route, so
//! file text never comes here: llm only says when `search` may use the CPU.
//!
//! While a lease is held llm's model stays off and the loop sleeps in `recv`,
//! answering requests as they come: the holder's `agent-lease` checks get `go`,
//! other agents' commands, `warm` and `health` their answers. The lease is
//! taken back, and the holder hears `wait` at its next check, when the person's
//! request or the holder's own `agent-stop` comes (served next by the main
//! loop), when a job of a higher class waits, when the job runs out of its time
//! per request, or when no check has come for `jobs::LEASE_UNUSED_MS`.

use super::{Running, health_while_job, job_poll, now};
use crate::Backends;
use agentsched::jobs::Jobs;
use alloc::format;
use kabi::handle::RecvInfo;
use user::{println, sys};

/// How long a look for a request waits while the lease is held: llm has
/// nothing to compute, and a request ends the wait as it comes.
const LEASE_POLL_MS: u64 = 50;

/// Holds lease `ticket`, `owner`'s, until it is taken back; `Some(len)` when
/// the request that took it back is in `request`, for the main loop.
pub(super) fn run(
    backends: &mut Backends,
    ticket: u64,
    owner: u64,
    request: &mut [u8],
    caller: &mut RecvInfo,
) -> Option<usize> {
    let began = sys::time_ns();
    let left_ns = backends.jobs.time_left_ms(ticket).saturating_mul(1_000_000);
    let until = began.saturating_add(left_ns);
    let tps10 = match &backends.local {
        Some(Ok(local)) => local.tps10(),
        _ => 0,
    };
    let said = backends.health_said.clone();
    let health = move || health_while_job(said.as_deref(), tps10);
    let running = Running {
        ticket,
        owner,
        health: &health,
    };
    let mut jobs = core::mem::replace(
        &mut backends.jobs,
        Jobs::new(agentsched::Config::default(), 0),
    );
    let mut came = None;
    let why = loop {
        let now_ns = sys::time_ns();
        if now_ns >= until {
            break "out of time";
        }
        if jobs.lease_unused(now_ns / 1_000_000) {
            break "unused";
        }
        job_poll(
            request,
            caller,
            &mut came,
            &mut jobs,
            &running,
            LEASE_POLL_MS,
        );
        if came.is_some() {
            break "a request came";
        }
        // Its holder's new run dropped it.
        if jobs.job(ticket).is_none() {
            break "dropped";
        }
        if jobs.outranked(ticket) {
            break "outranked";
        }
    };
    let tokens = jobs.end_lease(ticket, now());
    backends.jobs = jobs;
    let class = backends
        .jobs
        .scheduler()
        .class_of(agentsched::AgentId(owner as u32))
        .map_or_else(|| "no class".into(), |c| format!("{c:?}"));
    println!(
        "agent: run of job {ticket} ({class}, lease): {tokens} tokens in {} ms; {why}",
        (sys::time_ns() - began) / 1_000_000
    );
    came
}
