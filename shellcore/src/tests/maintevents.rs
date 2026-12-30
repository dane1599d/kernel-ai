//! What `maint` may read of the action log (agents X1): the system events (`S`
//! records) and nothing else, from the point it starts at; and how the panel's
//! header shows it.

use super::agentstep::{step, with_agent};
use super::maintreads::MachineHost;
use super::*;
use crate::actlog::System;
use crate::maintstep::ALIVE_NS;
use alloc::vec;
use goalcore::AgentState;

const MAINT: u64 = 4;

fn event(id: u64, owner: &str, text: &str) -> System {
    System {
        id,
        t_ns: 5,
        owner: owner.into(),
        text: text.into(),
    }
}

#[test]
fn maint_starts_from_the_newest_record_and_then_reads_only_system_events_after_it() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    shell
        .log
        .system(event(3, "desktop", "the display was reset"));
    // The first read gives where the log is, and none of its past.
    assert_eq!(step(&mut shell, MAINT, "events"), "ok events 3");
    shell.log.system(event(4, "fs", "a write failed"));
    shell.log.system(event(5, "net", "link\nwas   down"));
    assert_eq!(
        step(&mut shell, MAINT, "events 3"),
        "ok events 5\n4 fs a write failed\n5 net link was down"
    );
    // Nothing new: it stays where it was.
    assert_eq!(step(&mut shell, MAINT, "events 5"), "ok events 5");
    assert!(step(&mut shell, MAINT, "events x").starts_with("err "));
}

fn entry(id: u64, request: &str) -> crate::actlog::Entry {
    crate::actlog::Entry {
        agent: agentid::Name::kai(),
        id,
        t_ns: 0,
        form: crate::actlog::Form::Call,
        of: None,
        tier: None,
        pack: None,
        consent: String::from("typed"),
        state: crate::actlog::State::Done,
        request: request.into(),
        script: format!("note(\"{request}\")"),
        outcome: format!("ran {request}"),
        changes: vec![],
    }
}

#[test]
fn the_persons_entries_between_events_never_reach_maint_and_the_cursor_moves_past_them() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    shell.log.system(event(1, "fs", "a write failed"));
    shell.log.push(entry(2, "SECRET-LINE-OF-THE-PERSON"));
    shell.log.system(event(3, "net", "link down"));
    shell.log.push(entry(4, "ANOTHER-SECRET"));
    let told = step(&mut shell, MAINT, "events 0");
    assert_eq!(told, "ok events 3\n1 fs a write failed\n3 net link down");
    assert!(!told.contains("SECRET"), "{told}");
    // Only an entry is new: the cursor still moves, to its number.
    let told = step(&mut shell, MAINT, "events 3");
    assert_eq!(told, "ok events 4");
    shell.log.push(entry(5, "SECRET-AGAIN"));
    assert_eq!(step(&mut shell, MAINT, "events 4"), "ok events 5");
}

#[test]
fn a_cursor_ahead_of_the_log_starts_again_from_its_end() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    shell.log.system(event(2, "fs", "a write failed"));
    assert_eq!(step(&mut shell, MAINT, "events 500"), "ok events 2");
    shell.log.system(event(3, "fs", "again"));
    assert_eq!(
        step(&mut shell, MAINT, "events 2"),
        "ok events 3\n3 fs again"
    );
}

#[test]
fn a_shell_that_was_away_does_not_show_maint_paused() {
    let host = MachineHost::new();
    let mut shell = Shell::new(Rc::clone(&host) as Rc<dyn Host>, DEFAULT_CONFIG);
    step(&mut shell, MAINT, "events");
    assert!(shell.take_agent_header().is_some());
    // One long turn of the shell's own: nothing could have been served.
    host.clock.set(host.clock.get() + 3 * ALIVE_NS);
    assert_eq!(shell.take_agent_header(), None, "still working");
    // Then maint is quiet for a while with the shell about: paused.
    for _ in 0..3 {
        host.clock.set(host.clock.get() + ALIVE_NS / 4);
        assert_eq!(shell.take_agent_header(), None);
    }
    host.clock.set(host.clock.get() + ALIVE_NS / 4);
    assert_eq!(
        shell.take_agent_header(),
        Some(vec![("maint", AgentState::Paused)])
    );
}

#[test]
fn an_answer_has_at_most_eight_events_and_goes_on_from_the_last_given() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    for id in 1..=12 {
        shell.log.system(event(id, "fs", "again"));
    }
    let told = step(&mut shell, MAINT, "events 0");
    assert!(told.starts_with("ok events 8\n"), "{told}");
    assert_eq!(told.lines().count(), 9);
    let told = step(&mut shell, MAINT, "events 8");
    assert!(told.starts_with("ok events 12\n"), "{told}");
    let long = "x".repeat(300);
    shell.log.system(event(13, "fs", &long));
    assert!(step(&mut shell, MAINT, "events 12").len() < 120);
}

#[test]
fn the_persons_entries_are_not_in_what_maint_reads_and_no_one_else_reads_it() {
    let (_, mut shell, other) = with_agent();
    shell.log.system(event(90, "fs", "a write failed"));
    for badge in [other, 2] {
        let told = step(&mut shell, badge, "events 0");
        assert!(told.contains("only the maint agent"), "{told}");
    }
    let told = step(&mut shell, MAINT, "events 0");
    assert_eq!(told, "ok events 90\n90 fs a write failed");
}

#[test]
fn the_header_shows_maint_working_while_it_steps_and_paused_after_and_goals_as_it_says() {
    let host = MachineHost::new();
    let mut shell = Shell::new(Rc::clone(&host) as Rc<dyn Host>, DEFAULT_CONFIG);
    // Nobody has been seen: nothing to show.
    assert_eq!(shell.take_agent_header(), None);
    step(&mut shell, MAINT, "events");
    assert_eq!(
        shell.take_agent_header(),
        Some(vec![("maint", AgentState::Working)])
    );
    assert_eq!(shell.take_agent_header(), None, "told once");
    // goals says it is waiting: both are shown, goals first.
    step(&mut shell, 2, "state waiting");
    assert_eq!(
        shell.take_agent_header(),
        Some(vec![
            ("goals", AgentState::Waiting),
            ("maint", AgentState::Working)
        ])
    );
    // maint stops stepping; the shell goes on passing.
    for _ in 0..3 {
        host.clock.set(host.clock.get() + ALIVE_NS / 4);
        assert_eq!(shell.take_agent_header(), None);
    }
    host.clock.set(host.clock.get() + ALIVE_NS / 4);
    assert_eq!(
        shell.take_agent_header(),
        Some(vec![
            ("goals", AgentState::Waiting),
            ("maint", AgentState::Paused)
        ])
    );
    assert_eq!(shell.take_agent_header(), None);
}

/// A restarted `desktop` starts blank, though nothing changed: it is given the
/// header again, once; with nothing to show there is nothing to give.
#[test]
fn the_header_is_given_again_to_a_desktop_that_restarted() {
    let host = MachineHost::new();
    let mut shell = Shell::new(Rc::clone(&host) as Rc<dyn Host>, DEFAULT_CONFIG);
    step(&mut shell, MAINT, "events");
    step(&mut shell, 2, "state waiting");
    let shown = Some(vec![
        ("goals", AgentState::Waiting),
        ("maint", AgentState::Working),
    ]);
    assert_eq!(shell.take_agent_header(), shown);
    assert_eq!(shell.take_agent_header(), None);
    shell.tell_agent_header_again();
    assert_eq!(shell.take_agent_header(), shown);
    assert_eq!(shell.take_agent_header(), None);
    // Nothing to show before anyone was seen: nothing to give again.
    let mut quiet = Shell::new(Rc::clone(&host) as Rc<dyn Host>, DEFAULT_CONFIG);
    quiet.tell_agent_header_again();
    assert_eq!(quiet.take_agent_header(), None);
}
