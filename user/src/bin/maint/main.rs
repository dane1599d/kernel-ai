//! The `maint` agent (ADR 0013 section 7; row X1 of `docs/plans/agents-os.md`):
//! the built-in agent whose routes carry badge 4. It watches the machine's health
//! and proposes; it applies nothing.
//!
//! - **What it reads.** Twice a second it asks the shell for the supervisor's list
//!   of services (`agent-step services`, the same list a typed `services` shows)
//!   and gives it to `maintcore`, which sees a restart in a service's pid changing.
//! - **What it does about it.** A crash loop (3 restarts in 10 minutes) or a fault
//!   becomes one line for the panel (`agent-step post <line>`, G3's door), saying
//!   what was seen and the read the person may run (`:fault <service>`). The same
//!   service is not proposed again for an hour.
//! - **What it cannot do.** It holds no handle and no `agent-step` call that
//!   changes anything: the shell gives `maint` two steps, `services` and `post`,
//!   and refuses the rest. A change the line leads to is the person's, typed and
//!   decided at its own tier.
//!
//! It serves nothing: routes form no cycle (ADR 0001), so everything goes one way,
//! from here to the shell over the badged route. Not yet read: SCHED_STATS, the
//! health summary and `S` records, which come when the shell has a step for them.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use maintcore::{Listed, Watch};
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
    // The last failure said, so an unreachable shell is said once.
    let mut said = String::new();
    loop {
        match call_shell("agent-step services").and_then(|reply| parse(&reply)) {
            Ok(listing) => {
                said.clear();
                let at_ms = sys::time_ns() / 1_000_000;
                for proposal in watch.poll(&listing, at_ms) {
                    proposals += 1;
                    println!("maint: proposal {proposals}: {}", proposal.line);
                    match call_shell(&format!("agent-step post {}", proposal.line)) {
                        Ok(reply) if reply.starts_with("ok") => {}
                        Ok(reply) => println!("maint: the panel's line was not posted: {reply}"),
                        Err(why) => println!("maint: the panel's line was not posted: {why}"),
                    }
                }
            }
            Err(why) if why != said => {
                println!("maint: the services were not read: {why}");
                said = why;
            }
            Err(_) => {}
        }
        sys::sleep_ms(POLL_MS);
    }
}

/// `ok services name=pid name=stopped ...` as the shell answers.
fn parse(reply: &str) -> Result<Vec<Listed>, String> {
    let rest = reply
        .strip_prefix("ok services")
        .ok_or_else(|| reply.to_string())?;
    rest.split_whitespace()
        .map(|word| {
            let (name, state) = word.split_once('=').ok_or_else(|| reply.to_string())?;
            let pid = match state {
                "stopped" => None,
                pid => Some(pid.parse::<u64>().map_err(|_| reply.to_string())?),
            };
            Ok((name.to_string(), pid))
        })
        .collect()
}

/// One request to the shell on this agent's badged route, and its reply.
fn call_shell(text: &str) -> Result<String, String> {
    let shell = route(SHELL).ok_or("no route to the shell (uses=llm+shell)")?;
    let mut reply = alloc::vec![0u8; kabi::MAX_MESSAGE];
    let len = sys::call_route(shell, text.as_bytes(), &mut reply, STEP_MS)
        .map_err(|error| format!("shell: {error:?}"))?;
    Ok(String::from_utf8_lossy(&reply[..len.min(reply.len())]).into_owned())
}
