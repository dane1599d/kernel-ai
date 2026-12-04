//! llm's side of the search service's lease (S3a; `agentsched::jobs`'s
//! `lease`). The embedder runs in `search`, which holds no network route, so
//! file text never comes here: llm only says when `search` may use the CPU.
//!
//! While a lease is held llm's model stays off and the loop sleeps in `recv`,
//! answering requests as they come: the holder's `agent-lease` checks get `go`,
//! other agents' commands their answers, and `health` and `warm` what the main
//! loop gives, since the lease leaves the model and its slots as they were. The
//! lease is taken back, and the holder hears `wait` at its next check, when the
//! person's request or the holder's own `agent-stop` comes (served next by the
//! main loop), when a job of a higher class waits, when the job runs out of its
//! time per request, or when no check has come for `jobs::LEASE_UNUSED_MS`. A
//! check past the lease's tokens ends it at once.

use super::{Running, job_poll, now};
use crate::{Backends, MAX_ERROR_CHARS, health};
use agentsched::jobs::Jobs;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use kabi::handle::RecvInfo;
use llmproto::{http, script};
use user::{println, sys};

/// How long a look for a request waits while the lease is held: llm has
/// nothing to compute, and a request ends the wait as it comes.
const LEASE_POLL_MS: u64 = 50;

/// The main loop's `warm` reply here: an agent's job, a lease too, is handed
/// out only once no slot is left to warm (`local_warmable`), and a lease warms
/// or cools none. (A test boot's `cold_ms` window, desk-warming's, which
/// takes no lease, is not mirrored.)
const WARM: &str = "ok yes";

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
    let mut jobs = core::mem::replace(
        &mut backends.jobs,
        Jobs::new(agentsched::Config::default(), 0),
    );
    let mut came = None;
    let why = {
        // `health` as the main loop answers it: the state of the model and back
        // end there is (warming, ready, failed, remote or none), never "ready"
        // for one that cannot run, so `updated`'s trial judges the real model.
        let mut response = vec![];
        // `status` is the model's state as it is when the lease begins: nothing is
        // asked of a server for it.
        let status_now = crate::status::reply(backends);
        let status_reply = || status_now.clone();
        let mut health_now = || {
            response.resize(http::MAX_RESPONSE, 0);
            let reply = match health(backends, &mut response) {
                Ok(text) => format!("ok {text}"),
                Err(error) => format!("err {}", script::error_line(&error, MAX_ERROR_CHARS)),
            };
            backends.health_said = Some(reply.clone());
            reply
        };
        let mut running = Running {
            ticket,
            owner,
            health: &mut health_now,
            status: &status_reply,
            warm: WARM,
        };
        loop {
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
                &mut running,
                LEASE_POLL_MS,
            );
            if came.is_some() {
                break "a request came";
            }
            // Ended by a check past its tokens, or dropped by its holder's new run.
            if jobs.lease_held() != Some(ticket) || jobs.job(ticket).is_none() {
                break "ended";
            }
            if jobs.outranked(ticket) {
                break "outranked";
            }
        }
    };
    let tokens = jobs.end_lease(ticket, now());
    backends.jobs = jobs;
    let class = backends
        .jobs
        .scheduler()
        .class_of(agentsched::AgentId(owner as u32))
        .map_or_else(|| String::from("no class"), |c| format!("{c:?}"));
    println!(
        "agent: run of job {ticket} ({class}, lease): {tokens} tokens in {} ms; {why}",
        (sys::time_ns() - began) / 1_000_000
    );
    came
}
