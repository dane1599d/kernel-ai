//! What `maint` may ask the shell (agents X1): read the services and post a line
//! for the panel. Both are the agent's alone; neither changes anything.

use super::agentstep::{step, with_agent};
use super::*;

const MAINT: u64 = 4;

#[test]
fn maint_reads_the_services_the_supervisor_lists() {
    let host = FakeHost::new();
    host.lists_services.set(true);
    host.services
        .borrow_mut()
        .extend([("shell".to_string(), true), ("crasher".to_string(), false)]);
    let mut shell = shell(&host);
    let told = step(&mut shell, MAINT, "services");
    assert!(told.starts_with("ok services "), "{told}");
    assert!(
        told.contains(" shell=") && told.contains(" crasher=stopped"),
        "{told}"
    );
}

#[test]
fn another_agent_reads_no_services_and_a_list_that_fails_is_an_error() {
    let (_, mut shell, other) = with_agent();
    let told = step(&mut shell, other, "services");
    assert!(told.contains("only the maint agent"), "{told}");
    // The fake cannot list services unless told to: its refusal comes back.
    let told = step(&mut shell, MAINT, "services");
    assert!(told.starts_with("err "), "{told}");
}

#[test]
fn maints_post_is_kept_for_the_panel_but_it_may_not_queue_or_set_the_state() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    assert_eq!(
        step(
            &mut shell,
            MAINT,
            "post crasher restarted 3 times in 10 minutes. Look at why with :fault crasher?"
        ),
        "ok posted"
    );
    assert_eq!(shell.take_goal_posts().len(), 1);
    for call in ["next", "report 1 ok", "state working"] {
        let told = step(&mut shell, MAINT, call);
        assert!(told.contains("only the goals agent"), "{call}: {told}");
    }
    assert_eq!(shell.take_goal_agent_state(), None);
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
