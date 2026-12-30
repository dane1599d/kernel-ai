//! The `maint` agent (ADR 0013 section 7; row X1 of `docs/plans/agents-os.md`):
//! the built-in agent whose routes carry badge 4. It watches the machine's health
//! and proposes; it applies nothing.
//!
//! - **What it reads.** Twice a second it asks the shell for the supervisor's
//!   records of the services (`agent-step services`: each one's restarts by the
//!   restart policy, with their times, and whether it was given up) and gives them
//!   to `maintcore`. The supervisor counts the restarts, so a service that waits
//!   out a long backoff, or one the person restarted, is counted right.
//! - **What it does about it.** A crash loop (3 restarts in 10 minutes) or a
//!   service the supervisor gave up on becomes one line for the panel (`agent-step
//!   post <line>`), shown under `maint`'s name with the read the person may run
//!   (`ps`). The same service is not proposed again for an hour. A line the shell
//!   would not take is proposed again at the next sighting.
//! - **What it cannot do.** It holds no handle and no `agent-step` call that
//!   changes anything: the shell gives `maint` two steps, `services` and `post`,
//!   and refuses the rest. A change the line leads to is the person's, typed and
//!   decided at its own tier.
//!
//! - **The machine.** Every [`STATS_MS`] it asks for the CPUs' load (`agent-step
//!   stats`, SCHED_STATS summed up by the shell into one number) and every
//!   [`HEALTH_MS`] for the local model's state (`agent-step health`). Both are
//!   one line with no process or service in it; the shell answers `later` when
//!   one is not due and `waiting` while a card waits for the person. A load over 95% for 5 minutes, or
//!   a model that has not been able to run for a minute, is one proposal too. The
//!   start line's `busy_permille=` and `busy_ms=` set the first limit, `stats_ms=`
//!   how often it is read, for a case that cannot wait 5 minutes.
//!
//! - **The log's system events.** Every [`EVENTS_MS`] it asks the shell for the
//!   system events (`S` records) the action log gained since it began (`agent-step
//!   events`: only those, never the person's entries). One whose owner is a service
//!   is that service reporting a fault: one proposal for it an hour, as for a crash
//!   loop. The shell shows `maint` in the panel's header, working while it makes
//!   steps and paused when it stops.
//!
//! It serves nothing: routes form no cycle (ADR 0001), so everything goes one way,
//! from here to the shell over the badged route. Not yet read: the protected
//! services (`llm`, `shell`, `supervisor`, which the supervisor leaves out of its
//! lists).

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use maintcore::{Limits, Proposal, Seen, Signal, Watch};
use user::{arg, args, println, route, sys};

user::entry!(main);

/// How long the shell may take with a step.
const STEP_MS: u64 = 10_000;
/// How often the list is read.
const POLL_MS: u64 = 500;
/// How often the CPUs' load is read, unless `stats_ms=` says otherwise. The shell
/// gives it no oftener than every 10 s.
const STATS_MS: u64 = 30_000;
/// The most faults waiting to be proposed again.
const MAX_RETRIES: usize = 8;
/// How often the system events (`S` records) are read.
const EVENTS_MS: u64 = 2_000;
/// How often the model's state is read; the shell gives it no oftener than every
/// minute.
const HEALTH_MS: u64 = 60_000;
/// The shell's route, after llm's in the plan line's `uses=llm+shell`.
const SHELL: usize = 1;

fn main() -> i32 {
    println!("up; maint agent");
    let started = args();
    let number = |key: &str, default: u64| {
        arg(&started, key)
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let defaults = Limits::default();
    let mut watch = Watch::with_limits(Limits {
        busy_permille: number("busy_permille", u64::from(defaults.busy_permille)) as u32,
        busy_ms: number("busy_ms", defaults.busy_ms),
    });
    let stats_ms = number("stats_ms", STATS_MS);
    let mut proposals = 0u32;
    // Reads that failed in a row: the supervisor may be busy with its first start
    // pass, so one is let go and a second is said (once, until a read succeeds).
    let mut failed = 0u32;
    // When the load and the model's state were last read, and whether a read of
    // each has been said to fail.
    let mut stats_at = 0u64;
    let mut health_at = 0u64;
    let mut model_state = String::new();
    let mut said = [false; 3];
    // The newest record of the action log seen: `maint` starts from the log's end.
    let mut events_at = 0u64;
    let mut after: Option<u64> = None;
    // The services the supervisor listed at the last read: an event is a fault
    // of one of those, and of no name `maint` was not shown (the protected
    // services are not in the list).
    let mut known: Vec<String> = Vec::new();
    // Faults whose line the shell would not take, and when to propose them again:
    // an event is read once, so the retry is `maint`'s.
    let mut retry: Vec<(String, u64)> = Vec::new();
    loop {
        let now = sys::time_ns() / 1_000_000;
        match call_shell("agent-step services").and_then(|reply| parse(&reply)) {
            Ok(seen) => {
                failed = 0;
                known = seen.iter().map(|s| s.name.clone()).collect();
                for proposal in watch.poll(&seen, now) {
                    propose(&mut watch, &mut proposals, proposal);
                }
            }
            Err(why) => {
                failed += 1;
                if failed == 2 {
                    println!("maint: the services were not read: {}", plain(&why));
                }
            }
        }
        let due: Vec<String> = retry
            .iter()
            .filter(|(_, at)| now >= *at)
            .map(|(owner, _)| owner.clone())
            .collect();
        retry.retain(|(_, at)| now < *at);
        for owner in due.into_iter().filter(|o| known.contains(o)) {
            fault(&mut watch, &mut proposals, &mut retry, owner, now);
        }
        if now.saturating_sub(events_at) >= EVENTS_MS {
            events_at = now;
            let ask = match after {
                Some(after) => format!("agent-step events {after}"),
                None => String::from("agent-step events"),
            };
            match call_shell(&ask).and_then(|reply| events(&reply)) {
                Ok((upto, owners)) => {
                    said[2] = false;
                    if after.is_none() {
                        println!("maint: reading the system events after record {upto}");
                    }
                    after = Some(upto);
                    for owner in owners.into_iter().filter(|o| known.contains(o)) {
                        fault(&mut watch, &mut proposals, &mut retry, owner, now);
                    }
                }
                Err(why) if !said[2] => {
                    said[2] = true;
                    println!("maint: the system events were not read: {}", plain(&why));
                }
                Err(_) => {}
            }
        }
        if now.saturating_sub(stats_at) >= stats_ms {
            let reply = call_shell("agent-step stats");
            // From when the shell answered, not from when it was asked: its own
            // gap runs from its side of the call.
            stats_at = sys::time_ns() / 1_000_000;
            match reply.and_then(|reply| match not_due(&reply, "stats") {
                true => Ok(None),
                false => field(&reply, "stats busy").map(Some),
            }) {
                Ok(None) => {}
                Ok(Some(busy)) => {
                    said[0] = false;
                    if let Some(proposal) = watch.load(busy as u32, now) {
                        propose(&mut watch, &mut proposals, proposal);
                    }
                }
                Err(why) if !said[0] => {
                    said[0] = true;
                    println!("maint: the load was not read: {}", plain(&why));
                }
                Err(_) => {}
            }
        }
        if now.saturating_sub(health_at) >= HEALTH_MS {
            let reply = call_shell("agent-step health");
            health_at = sys::time_ns() / 1_000_000;
            match reply {
                Ok(reply) if not_due(&reply, "health") => {}
                Ok(reply) if reply.starts_with("ok health state=") => {
                    said[1] = false;
                    // Said when the state is first read and when it changes, so a
                    // boot's console shows the read worked.
                    let state = reply.trim_end().trim_start_matches("ok health state=");
                    if model_state != state {
                        model_state = String::from(state);
                        println!("maint: the model's state is {state}");
                    }
                    let failed = state == "failed";
                    if let Some(proposal) = watch.model(failed, now) {
                        propose(&mut watch, &mut proposals, proposal);
                    }
                }
                // llm loading or busy does not answer in a moment: no reading.
                Ok(reply) if !said[1] => {
                    said[1] = true;
                    println!("maint: the model's state was not read: {}", plain(&reply));
                }
                Err(why) if !said[1] => {
                    said[1] = true;
                    println!("maint: the model's state was not read: {}", plain(&why));
                }
                _ => {}
            }
        }
        sys::sleep_ms(POLL_MS);
    }
}

/// Logs a proposal and posts it for the panel; one the shell would not take is
/// forgotten, so it is made again after a back-off.
/// Whether the line was posted.
fn propose(watch: &mut Watch, proposals: &mut u32, proposal: Proposal) -> bool {
    *proposals += 1;
    println!("maint: proposal {proposals}: {}", proposal.line);
    if let Err(why) = post(&proposal.line) {
        println!("maint: the panel's line was not posted: {why}");
        watch.unpropose(&proposal.service);
        return false;
    }
    true
}

/// A fault `owner` reported, as an event: one proposal for it, and if the shell
/// would not take the line, another try after the back-off (at most
/// [`MAX_RETRIES`] waiting).
fn fault(
    watch: &mut Watch,
    proposals: &mut u32,
    retry: &mut Vec<(String, u64)>,
    owner: String,
    now: u64,
) {
    let signal = Signal::Fault {
        service: owner.clone(),
        at_ms: now,
    };
    if let Some(proposal) = watch.observe(signal)
        && !propose(watch, proposals, proposal)
        && retry.len() < MAX_RETRIES
        && !retry.iter().any(|(o, _)| *o == owner)
    {
        retry.push((owner, now + maintcore::RETRY_MS));
    }
}

/// Whether the shell said the reading is not due (`ok stats later`, `ok health
/// waiting`): it is no failure, and nothing was read.
fn not_due(reply: &str, what: &str) -> bool {
    reply
        .strip_prefix("ok ")
        .and_then(|rest| rest.strip_prefix(what))
        .is_some_and(|rest| matches!(rest.trim(), "later" | "waiting"))
}

/// `ok events <upto>` and a line `<id> <owner> <text>` for each system event: how
/// far the log was read, and the owner of each event. The text is the log's, not
/// shown in a proposal; the owner must be a service's name to be one.
fn events(reply: &str) -> Result<(u64, Vec<String>), String> {
    let mut lines = reply
        .strip_prefix("ok events ")
        .ok_or_else(|| reply.to_string())?
        .lines();
    let upto = lines
        .next()
        .and_then(|first| first.trim().parse().ok())
        .ok_or_else(|| reply.to_string())?;
    let owners = lines
        .filter_map(|line| line.split(' ').nth(1))
        .map(String::from)
        .collect();
    Ok((upto, owners))
}

/// The number after `key=` in a reply `ok <key>=<n> ...`.
fn field(reply: &str, key: &str) -> Result<u64, String> {
    reply
        .strip_prefix("ok ")
        .and_then(|rest| rest.strip_prefix(key))
        .and_then(|rest| rest.strip_prefix('='))
        .and_then(|rest| rest.split(' ').next())
        .and_then(|number| number.parse().ok())
        .ok_or_else(|| reply.to_string())
}

/// One line for the panel, through the shell.
fn post(line: &str) -> Result<(), String> {
    let reply = call_shell(&format!("agent-step post {line}"))?;
    match reply.starts_with("ok") {
        true => Ok(()),
        false => Err(plain(&reply)),
    }
}

/// `text` as a short printable line, for the log.
fn plain(text: &str) -> String {
    text.chars()
        .map(|c| if (' '..='~').contains(&c) { c } else { ' ' })
        .take(80)
        .collect()
}

/// `ok services name:pid:flags:times ...` as the shell relays the supervisor's
/// records.
fn parse(reply: &str) -> Result<Vec<Seen>, String> {
    let rest = reply
        .strip_prefix("ok services")
        .ok_or_else(|| reply.to_string())?;
    let health = supervise::parse_health(&format!("ok{rest}"))
        .ok_or_else(|| String::from("the records were not in the supervisor's shape"))?;
    Ok(health
        .into_iter()
        .map(|h| Seen {
            name: h.name,
            gave_up: h.gave_up,
            stopped: h.stopped,
            restarts: h.restarts,
        })
        .collect())
}

/// One request to the shell on this agent's badged route, and its reply.
fn call_shell(text: &str) -> Result<String, String> {
    let shell = route(SHELL).ok_or("no route to the shell (uses=llm+shell)")?;
    let mut reply = alloc::vec![0u8; kabi::MAX_MESSAGE];
    let len = sys::call_route(shell, text.as_bytes(), &mut reply, STEP_MS)
        .map_err(|error| format!("shell: {error:?}"))?;
    Ok(String::from_utf8_lossy(&reply[..len.min(reply.len())]).into_owned())
}
