//! What `goals` posts for the panel (G3): a check-in line, "waiting for you" and
//! how the agent stands. Only `goals` may post; the lines are kept as one printable
//! line; the shell gives them to `desktop` once.

use super::agentstep::{step, with_agent};
use super::*;

const GOALS: u64 = 2;

#[test]
fn a_posted_line_is_kept_as_one_printable_line_and_given_once() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    assert_eq!(
        step(
            &mut shell,
            GOALS,
            "post Goal 'x': 1 steps done;\n\tnext: \u{1b}[2Jmore  waiting on: nothing"
        ),
        "ok posted"
    );
    assert_eq!(
        shell.take_goal_posts(),
        ["Goal 'x': 1 steps done; next: [2Jmore waiting on: nothing"]
    );
    assert!(shell.take_goal_posts().is_empty());
}

#[test]
fn an_empty_post_and_a_post_from_another_agent_are_refused() {
    let (_, mut shell, other) = with_agent();
    assert!(step(&mut shell, GOALS, "post  \n").starts_with("err "));
    assert!(shell.take_goal_posts().is_empty());
    let told = step(&mut shell, other, "post Goal 'x' is waiting for you: hello");
    assert!(told.contains("only the goals agent"), "{told}");
    let told = step(&mut shell, other, "state working");
    assert!(told.contains("only the goals agent"), "{told}");
    assert_eq!(shell.take_goal_agent_state(), None);
    assert!(shell.take_goal_posts().is_empty());
}

#[test]
fn more_than_eight_waiting_lines_drop_the_oldest() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    for n in 0..10 {
        step(&mut shell, GOALS, &format!("post line {n}"));
    }
    let posts = shell.take_goal_posts();
    assert_eq!((posts.len(), posts[0].as_str()), (8, "line 2"));
}

#[test]
fn the_agents_state_is_told_when_it_changes() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    assert_eq!(shell.take_goal_agent_state(), None);
    step(&mut shell, GOALS, "state waiting");
    assert_eq!(
        shell.take_goal_agent_state(),
        Some(Some(goalcore::AgentState::Waiting))
    );
    // The same again is no change.
    step(&mut shell, GOALS, "state waiting");
    assert_eq!(shell.take_goal_agent_state(), None);
    step(&mut shell, GOALS, "state none");
    assert_eq!(shell.take_goal_agent_state(), Some(None));
    assert!(step(&mut shell, GOALS, "state busy").starts_with("err "));
}

/// A restarted `desktop` starts blank, though the state has not changed: it is
/// told again, once; with no state to show there is nothing to tell.
#[test]
fn the_agents_state_is_told_again_to_a_desktop_that_restarted() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    step(&mut shell, GOALS, "state paused");
    assert!(shell.take_goal_agent_state().is_some());
    assert_eq!(shell.take_goal_agent_state(), None);
    shell.tell_goal_agent_state_again();
    assert_eq!(
        shell.take_goal_agent_state(),
        Some(Some(goalcore::AgentState::Paused))
    );
    assert_eq!(shell.take_goal_agent_state(), None);
    step(&mut shell, GOALS, "state none");
    assert_eq!(shell.take_goal_agent_state(), Some(None));
    shell.tell_goal_agent_state_again();
    assert_eq!(shell.take_goal_agent_state(), None);
}
