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
//! It serves nothing: routes form no cycle (ADR 0001), so everything goes one way,
//! from here to the shell over the badged route. Not yet read: the protected
//! services (`llm`, `shell`, `supervisor`, which the supervisor leaves out of its
//! lists), SCHED_STATS, the health summary and `S` records.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use maintcore::{Seen, Watch};
use user::{println, route, sys};

user::entry!(main);

/// How long the shell may take with a step.
const STEP_MS: u64 = 10_000;
/// How often the list is read.
const POLL_MS: u64 = 500;
/// The shell's route, after llm's in the plan line's `uses=llm+shell`.
const SHELL: usize = 1;

fn main() -> i32 {
    println!("up; maint agent");
    let mut watch = Watch::new();
    let mut proposals = 0u32;
    // Reads that failed in a row: the supervisor may be busy with its first start
    // pass, so one is let go and a second is said (once, until a read succeeds).
    let mut failed = 0u32;
    loop {
        match call_shell("agent-step services").and_then(|reply| parse(&reply)) {
            Ok(seen) => {
                failed = 0;
                for proposal in watch.poll(&seen, sys::time_ns() / 1_000_000) {
                    proposals += 1;
                    println!("maint: proposal {proposals}: {}", proposal.line);
                    if let Err(why) = post(&proposal.line) {
                        println!("maint: the panel's line was not posted: {why}");
                        watch.unpropose(&proposal.service);
                    }
                }
            }
            Err(why) => {
                failed += 1;
                if failed == 2 {
                    println!("maint: the services were not read: {}", plain(&why));
                }
            }
        }
        sys::sleep_ms(POLL_MS);
    }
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
