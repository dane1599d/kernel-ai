//! Resuming a goal its budget or deadline stopped (`goalresume`): `goals` says
//! what stopped it in a closed set of words; the resume asks with the reason
//! and the goal's own first budget, and its Allow is `goal_extend`'s one yes,
//! given only while the goal is still stopped so; a deadline stop asks nothing
//! and points to `goal_extend(id, by=…)`.

use super::agentstep::{step, with_agent};
use super::*;
use crate::goalrows::GOALS_ONLY;

const GOALS: u64 = 2;
const SET: &str = r#"{"name":"goal_set","arguments":{"text":"tidy the files in notes/q3","steps":10,"tokens":5000,"wall":"2h"}}"#;
const RESUME: &str = r#"{"name":"goal_resume","arguments":{"id":1}}"#;

fn call(json: &str) -> Result<Call, ActError> {
    Ok(llmproto::act::parse(json).unwrap())
}

/// Goal 1 set on the person's Allow, its add taken and reported.
fn with_goal() -> (Rc<FakeHost>, Shell) {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    host.calls.borrow_mut().push_back(call(SET));
    shell.eval("keep tidying the files in notes/q3");
    let once = host.mint(1, "goal_set(1)");
    assert!(shell.eval(&format!("answer 1 allow once={once}")).ok);
    step(&mut shell, GOALS, "next");
    step(&mut shell, GOALS, "report 1 ok");
    (host, shell)
}

fn resume(host: &FakeHost, shell: &mut Shell) -> Reply {
    host.calls.borrow_mut().push_back(call(RESUME));
    shell.eval("resume goal 1")
}

fn allow(host: &FakeHost, shell: &mut Shell, asked: &Reply) -> Reply {
    let id = asked.confirm.expect("a card");
    let once = host.mint(id, "goal_extend(1)");
    shell.eval(&format!("answer {id} allow once={once}"))
}

fn question(reply: &Reply) -> String {
    let menu = termcore::menu::Menu::decode(&reply.to_wire()).expect("a card");
    String::from(menu.question())
}

#[test]
fn a_steps_stop_resumes_on_a_card_naming_the_goals_own_first_steps() {
    let (host, mut shell) = with_goal();
    assert_eq!(
        step(&mut shell, GOALS, "goal=1 stopped paused-steps"),
        "ok noted goal 1 stopped"
    );
    assert!(shell.goal_book_list().contains("goal 1 stopped"));
    let asked = resume(&host, &mut shell);
    assert_eq!(
        question(&asked),
        "Goal 1 used up its steps. Add 10 steps (20 in all) with goal_extend(1)?"
    );
    // Nothing is queued before the yes; the Allow is goal_extend's one yes.
    assert_eq!(step(&mut shell, GOALS, "next"), "ok none");
    let done = allow(&host, &mut shell, &asked);
    assert!(done.text.starts_with("Goal 1 given more"), "{done:?}");
    assert_eq!(
        step(&mut shell, GOALS, "next"),
        "ok #2 goal-extend 1 10 0 0 -"
    );
    let entry = shell.log.get(shell.log.last_id()).unwrap();
    assert_eq!(entry.changes[0].action, "goal_extend");
    assert_eq!(entry.script, "goal_extend(1)");
    assert_eq!(step(&mut shell, GOALS, "next"), "ok none");
}

#[test]
fn every_resource_that_ran_out_is_named_and_given_its_first_amount() {
    let (host, mut shell) = with_goal();
    step(&mut shell, GOALS, "goal=1 stopped paused-steps paused-time");
    let asked = resume(&host, &mut shell);
    assert_eq!(
        question(&asked),
        "Goal 1 used up its steps and time. Add 10 steps (20 in all), 2h time (4h in all) with goal_extend(1)?"
    );
    allow(&host, &mut shell, &asked);
    assert_eq!(
        step(&mut shell, GOALS, "next"),
        "ok #2 goal-extend 1 10 0 7200000 -"
    );
}

#[test]
fn the_amount_is_the_goals_never_the_models_arguments() {
    let (host, mut shell) = with_goal();
    step(&mut shell, GOALS, "goal=1 stopped paused-tokens");
    // goal_resume takes only an id: whatever else the model writes is no amount.
    host.calls.borrow_mut().push_back(call(
        r#"{"name":"goal_resume","arguments":{"id":1,"tokens":200000}}"#,
    ));
    let asked = shell.eval("resume goal 1");
    if asked.confirm.is_some() {
        assert!(
            question(&asked).contains("5000 tokens (10000 in all)"),
            "{asked:?}"
        );
    } else {
        assert!(!asked.ok, "{asked:?}");
    }
}

#[test]
fn an_allow_after_the_goal_went_on_or_was_cancelled_gives_nothing() {
    // Extended meanwhile: a second card for the same stop gives nothing.
    let (host, mut shell) = with_goal();
    step(&mut shell, GOALS, "goal=1 stopped paused-steps");
    let first = resume(&host, &mut shell);
    assert!(allow(&host, &mut shell, &first).ok);
    step(&mut shell, GOALS, "goal=1 stopped paused-steps");
    let second = resume(&host, &mut shell);
    // goals reports goal 1 running before the yes.
    let taken = step(&mut shell, GOALS, "next");
    let n = taken
        .strip_prefix("ok #")
        .and_then(|rest| rest.split(' ').next())
        .unwrap();
    step(
        &mut shell,
        GOALS,
        &format!("report {n} ok\ngoal 1 active 10/20"),
    );
    let late = allow(&host, &mut shell, &second);
    assert_eq!(late.text, "not extended: goal 1 is running now", "{late:?}");
    assert_eq!(step(&mut shell, GOALS, "next"), "ok none");
    // Cancelled meanwhile: refused with its state.
    let (host, mut shell) = with_goal();
    step(&mut shell, GOALS, "goal=1 stopped paused-steps");
    let card = resume(&host, &mut shell);
    let id = card.confirm.unwrap();
    shell.eval(&format!("answer {id} deny"));
    host.calls
        .borrow_mut()
        .push_back(call(r#"{"name":"goal_cancel","arguments":{"id":1}}"#));
    let cancel = shell.eval("cancel goal 1");
    let once = host.mint(cancel.confirm.unwrap(), "goal_cancel(1)");
    shell.eval(&format!(
        "answer {} allow once={once}",
        cancel.confirm.unwrap()
    ));
    let after = resume(&host, &mut shell);
    assert!(!after.ok && after.text.contains("cancelled"), "{after:?}");
}

#[test]
fn a_deadline_stop_asks_nothing_and_points_to_extend_by() {
    let (host, mut shell) = with_goal();
    step(
        &mut shell,
        GOALS,
        "goal=1 stopped paused-deadline paused-steps",
    );
    let reply = resume(&host, &mut shell);
    assert_eq!(
        reply.text,
        "Goal 1 is stopped: deadline and steps. Resuming needs a later deadline: goal_extend(1, by=…)"
    );
    assert!(!reply.ok && shell.pending.is_none(), "{reply:?}");
    assert_eq!(step(&mut shell, GOALS, "next"), "ok none");
}

#[test]
fn stopped_takes_only_the_closed_set_and_only_from_goals() {
    let (host, mut shell) = with_goal();
    for words in [
        "paused-steps because I said so",
        "paused",
        "done",
        "paused-steps paused-steps",
        "",
    ] {
        let reply = step(&mut shell, GOALS, &format!("goal=1 stopped {words}"));
        assert!(reply.starts_with("err "), "{words:?}: {reply}");
    }
    // Nothing was kept: the resume is a plain resume, never an extend.
    let resumed = resume(&host, &mut shell);
    assert!(
        resumed.text.contains("goal_resume(1)") && !resumed.text.contains("goal_extend"),
        "{resumed:?}"
    );
    let (_, mut other, badge) = with_agent();
    assert_eq!(
        step(&mut other, badge, "goal=1 stopped paused-steps"),
        format!("err {GOALS_ONLY}")
    );
}

#[test]
fn a_report_of_the_goal_still_stopped_keeps_its_resume_and_one_going_on_drops_it() {
    let (host, mut shell) = with_goal();
    step(&mut shell, GOALS, "goal=1 stopped paused-tokens");
    // The person's own extend gives steps, not the tokens it lacked.
    host.calls.borrow_mut().push_back(call(
        r#"{"name":"goal_extend","arguments":{"id":1,"steps":5}}"#,
    ));
    let asked = shell.eval("give goal 1 five more steps");
    assert!(allow(&host, &mut shell, &asked).ok);
    assert!(!shell.goal_book_list().contains("goal 1 stopped"));
    step(&mut shell, GOALS, "next");
    step(&mut shell, GOALS, "report 2 ok\ngoal 1 paused-tokens 3/15");
    assert!(shell.goal_book_list().contains("goal 1 stopped"));
    let card = resume(&host, &mut shell);
    assert!(
        question(&card).contains("5000 tokens (10000 in all)"),
        "{card:?}"
    );
    shell.eval(&format!("answer {} deny", card.confirm.unwrap()));
    // A report of it no longer stopped by itself drops the stop.
    host.calls
        .borrow_mut()
        .push_back(call(r#"{"name":"goal_pause","arguments":{"id":1}}"#));
    assert!(shell.eval("please pause goal 1 for now").ok);
    let taken = step(&mut shell, GOALS, "next");
    assert!(taken.starts_with("ok #3 goal-pause 1"), "{taken}");
    step(&mut shell, GOALS, "report 3 ok\ngoal 1 paused 3/15");
    assert!(
        shell.goal_book_list().contains("goal 1 paused"),
        "{}",
        shell.goal_book_list()
    );
}

#[test]
fn a_resume_adds_no_more_than_goal_sets_limits_leave() {
    let set = r#"{"name":"goal_set","arguments":{"text":"tidy the files in notes/q3","steps":400,"tokens":5000,"wall":"2h"}}"#;
    let host = FakeHost::new();
    let mut shell = shell(&host);
    host.calls.borrow_mut().push_back(call(set));
    shell.eval("keep tidying the files in notes/q3");
    let once = host.mint(1, "goal_set(1)");
    assert!(shell.eval(&format!("answer 1 allow once={once}")).ok);
    step(&mut shell, GOALS, "next");
    step(&mut shell, GOALS, "report 1 ok");
    step(&mut shell, GOALS, "goal=1 stopped paused-steps");
    let asked = resume(&host, &mut shell);
    assert_eq!(
        question(&asked),
        "Goal 1 used up its steps. Add 100 steps (500 in all) with goal_extend(1)?"
    );
    assert!(allow(&host, &mut shell, &asked).ok);
    // At the most, a stop resumes no more.
    step(&mut shell, GOALS, "goal=1 stopped paused-steps");
    let full = resume(&host, &mut shell);
    assert_eq!(
        full.text,
        "Goal 1 is stopped: steps, and has the most a goal may have"
    );
    assert!(!full.ok && shell.pending.is_none(), "{full:?}");
}
