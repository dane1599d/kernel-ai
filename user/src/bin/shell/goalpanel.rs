//! What `goals` posted for the panel (G3), given to `desktop`: each line it posted
//! (a check-in, "waiting for you") for the history, and how the agent stands for
//! the pane's header. The shell takes them from the goals agent's route
//! (`agent-step post`, `agent-step state`) and gives them here, once; the header also
//! shows `maint`, working while it makes steps and paused when it stops; `desktop`
//! takes them from the shell alone. `maint`'s lines (X1) come the same way, from
//! its own queue, and show under its name.

use crate::{desktop, report_to_desktop};
use alloc::string::String;
use alloc::vec::Vec;
use deskcore::panel_agents::{self, AgentState};
use shellcore::Shell;
use user::println;

/// One pass: the lines posted since the last, then the agent's state if it changed.
/// Nothing is taken while `desktop` is not there, so they wait for it.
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
    if let Some(agents) = shell.take_agent_header() {
        let shown: Vec<_> = agents
            .into_iter()
            .map(|(name, state)| (String::from(name), shown(state)))
            .collect();
        say(
            route,
            &panel_agents::encode_agents(&shown),
            "the agents' state",
        );
    }
}

fn shown(state: goalcore::AgentState) -> AgentState {
    match state {
        goalcore::AgentState::Working => AgentState::Working,
        goalcore::AgentState::Waiting => AgentState::Waiting,
        goalcore::AgentState::Paused => AgentState::Paused,
    }
}

fn say(route: kabi::handle::Handle, request: &str, what: &str) {
    match report_to_desktop(route, request) {
        Ok(answer) if answer == "ok" => {}
        Ok(answer) => println!("the panel was not given {what}: {answer}"),
        Err(why) => println!("the panel was not given {what}: {why}"),
    }
}
