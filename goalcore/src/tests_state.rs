//! The agent's state for the panel: what the person is to be told first.

use super::*;
use alloc::string::String;
use alloc::vec;

const T0: u64 = 1_000_000;

fn spec(text: &str) -> Spec {
    Spec {
        text: String::from(text),
        by_ms: None,
        scope: Scope {
            rows: vec![String::from("fs_list")],
            folders: vec![],
        },
        budget: Budget {
            steps: 4,
            tokens: 10_000,
            wall_ms: 3_600_000,
        },
        checkins: vec![],
        away_ok: true,
    }
}

#[test]
fn the_agent_is_idle_until_a_goal_is_approved() {
    let mut goals = Goals::new();
    assert_eq!(goals.agent_state(), None);
    let id = goals.set(spec("a"), T0).unwrap();
    assert_eq!(goals.agent_state(), None, "proposed is not the agent's yet");
    goals.approve(id, T0).unwrap();
    assert_eq!(goals.agent_state(), Some(AgentState::Working));
}

#[test]
fn waiting_for_the_person_outranks_working_and_paused_is_last() {
    let mut goals = Goals::new();
    let a = goals.set(spec("a"), T0).unwrap();
    let b = goals.set(spec("b"), T0).unwrap();
    goals.approve(a, T0).unwrap();
    goals.approve(b, T0).unwrap();
    goals.get_mut(a).unwrap().pause().unwrap();
    assert_eq!(goals.agent_state(), Some(AgentState::Working));
    goals.get_mut(b).unwrap().pause().unwrap();
    assert_eq!(goals.agent_state(), Some(AgentState::Paused));
    goals.resume(a).unwrap();
    goals.get_mut(a).unwrap().state = State::Waiting;
    assert_eq!(goals.agent_state(), Some(AgentState::Waiting));
    goals.get_mut(a).unwrap().state = State::Done;
    assert_eq!(goals.agent_state(), Some(AgentState::Paused));
}

#[test]
fn a_state_is_named_by_its_word_and_back() {
    for state in [AgentState::Working, AgentState::Waiting, AgentState::Paused] {
        assert_eq!(AgentState::from_word(state.word()), Some(state));
    }
    assert_eq!(AgentState::from_word("idle"), None);
}
