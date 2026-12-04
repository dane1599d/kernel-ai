//! What `goals` posted for the panel (G3), given to `desktop`: each line it posted
//! (a check-in, "waiting for you") for the history, and how the agent stands for
//! the pane's header. The shell takes them from the goals agent's route
//! (`agent-step post`, `agent-step state`) and gives them here, once; the header also
//! shows `maint`, working while it makes steps and paused when it stops; `desktop`
//! takes them from the shell alone. `maint`'s lines (X1) come the same way, from
//! its own queue, and show under its name.

use crate::{desktop, now_ms, report_to_desktop};
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};
use deskcore::panel_agents::{self, AgentState};
use shellcore::Shell;
use user::println;

/// How long the header waits to be given again after `desktop` did not take
/// it (as `give_appearance`'s retry, in ms).
const RETRY_MS: u64 = 10_000;
/// When it may be given again.
static RETRY_AT_MS: AtomicU64 = AtomicU64::new(0);

/// One pass: the lines posted since the last, then the header (goals and maint) if it changed.
/// Nothing is taken while `desktop` is not there, so they wait for it; a new
/// `desktop` (a restart) is given the header again, as it starts blank.
pub(crate) fn give(shell: &mut Shell) {
    let Some(route) = desktop() else {
        return;
    };
    for line in shell.take_goal_posts() {
        say(route, &panel_agents::encode_goal(&line), "a goal's line");
    }
    for line in shell.take_maint_posts() {
        if let Some(request) = panel_agents::encode_line("maint", &line) {
            say(route, &request, "maint's line");
        }
    }
    // After a refusal the header waits [`RETRY_MS`], so a desktop that keeps
    // refusing, or is slow, costs a call and a line only that often.
    if now_ms() < RETRY_AT_MS.load(Ordering::Relaxed) {
        return;
    }
    if let Some(agents) = shell.take_agent_header() {
        let shown: Vec<_> = agents
            .into_iter()
            .map(|(name, state)| (String::from(name), shown(state)))
            .collect();
        // Taken but not given: it is given again after [`RETRY_MS`].
        if !say(
            route,
            &panel_agents::encode_agents(&shown),
            "the agents' state",
        ) {
            shell.tell_agent_header_again();
            RETRY_AT_MS.store(now_ms() + RETRY_MS, Ordering::Relaxed);
        }
    }
}

fn shown(state: goalcore::AgentState) -> AgentState {
    match state {
        goalcore::AgentState::Working => AgentState::Working,
        goalcore::AgentState::Waiting => AgentState::Waiting,
        goalcore::AgentState::Paused => AgentState::Paused,
    }
}

/// Whether `desktop` took it.
fn say(route: kabi::handle::Handle, request: &str, what: &str) -> bool {
    match report_to_desktop(route, request) {
        Ok(answer) if answer == "ok" => true,
        Ok(answer) => {
            println!("the panel was not given {what}: {answer}");
            false
        }
        Err(why) => {
            println!("the panel was not given {what}: {why}");
            false
        }
    }
}
