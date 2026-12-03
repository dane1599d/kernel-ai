//! What `maint` may ask the shell (agents X1): read the supervisor's records of
//! the services and post a line for the panel, in a queue of its own. Both are the
//! agent's alone; neither changes anything.

use super::agentstep::{step, with_agent};
use super::*;

const MAINT: u64 = 4;
const GOALS: u64 = 2;

#[test]
fn maint_reads_the_supervisors_records_and_the_shell_adds_nothing() {
    let host = FakeHost::new();
    *host.health.borrow_mut() = Some("ok crasher:12:-:950,1000 notes:0:sg:-".into());
    let mut shell = shell(&host);
    assert_eq!(
        step(&mut shell, MAINT, "services"),
        "ok services crasher:12:-:950,1000 notes:0:sg:-"
    );
}

#[test]
fn another_agent_reads_no_records_and_a_failing_read_is_an_error() {
    let (_, mut shell, other) = with_agent();
    let told = step(&mut shell, other, "services");
    assert!(told.contains("only the maint agent"), "{told}");
    // `goals` is no reader of them either.
    let told = step(&mut shell, GOALS, "services");
    assert!(told.contains("only the maint agent"), "{told}");
    // The fake cannot answer unless told to: its refusal comes back.
    let told = step(&mut shell, MAINT, "services");
    assert!(told.starts_with("err "), "{told}");
}

#[test]
fn maints_post_has_a_queue_of_its_own_and_goals_lines_are_not_pushed_out() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    step(&mut shell, GOALS, "post Goal 'x' is waiting for you: hello");
    for n in 0..6 {
        assert_eq!(
            step(&mut shell, MAINT, &format!("post line {n}")),
            "ok posted"
        );
    }
    // The goals' line is where it was, and maint keeps its newest four.
    assert_eq!(shell.take_goal_posts().len(), 1);
    assert_eq!(
        shell.take_maint_posts(),
        ["line 2", "line 3", "line 4", "line 5"]
    );
    assert!(shell.take_maint_posts().is_empty());
    assert!(step(&mut shell, MAINT, "post  \n").starts_with("err "));
}

#[test]
fn a_goals_line_may_not_begin_as_maints_do() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    for line in ["maint: crasher restarted", "  Maint : x", "MAINT:x"] {
        let told = step(&mut shell, GOALS, &format!("post {line}"));
        assert!(told.starts_with("err "), "{line}: {told}");
    }
    assert!(shell.take_goal_posts().is_empty());
    // Words about maint further in, and other names, are the goal's own.
    for line in [
        "Goal 'x' asked maint: nothing",
        "maintenance: ok",
        "maint is fine",
    ] {
        assert_eq!(
            step(&mut shell, GOALS, &format!("post {line}")),
            "ok posted"
        );
    }
    assert_eq!(shell.take_goal_posts().len(), 3);
}

#[test]
fn maint_may_not_queue_or_set_the_goals_state_and_another_agent_may_not_post_for_it() {
    let (_, mut shell, other) = with_agent();
    for call in ["next", "report 1 ok", "state working"] {
        let told = step(&mut shell, MAINT, call);
        assert!(told.contains("only the goals agent"), "{call}: {told}");
    }
    let told = step(&mut shell, other, "post hello");
    assert!(told.contains("only the goals agent"), "{told}");
    assert_eq!(shell.take_goal_agent_state(), None);
    assert!(shell.take_maint_posts().is_empty() && shell.take_goal_posts().is_empty());
}

#[test]
fn maint_has_no_step_that_changes_anything() {
    let host = FakeHost::new();
    let procs = host.procs.borrow().clone();
    let mut shell = shell(&host);
    // A call as the act model writes one is not a step `maint` may run: it has no
    // actions in its roster entry.
    let told = step(
        &mut shell,
        MAINT,
        r#"{"name":"process_stop","arguments":{"name":"build-3"}}"#,
    );
    assert!(
        !told.starts_with("ok run") && !told.starts_with("ok asked"),
        "{told}"
    );
    assert_eq!(*host.procs.borrow(), procs, "nothing was stopped");
    assert!(!shell.desk_ask_waiting(), "and nothing asked");
}
