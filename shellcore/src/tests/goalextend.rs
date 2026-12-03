//! G2's rest: `goal_extend` asks with what it adds and queues it on the yes;
//! `goal_set` takes up to 500 steps and check-ins; a cancel offers to undo the
//! goal's own steps on a second card, never by default, and that card's call is
//! no row.

use super::agentstep::step;
use super::*;
use crate::goalrows::PERSON_ONLY;

const GOALS: u64 = 2;
const SET: &str = r#"{"name":"goal_set","arguments":{"text":"tidy the files in notes/q3","steps":10,"tokens":5000,"wall":"2h"}}"#;

fn call(json: &str) -> Result<Call, ActError> {
    Ok(llmproto::act::parse(json).unwrap())
}

/// Goal 1 set from `line` with `set` on the person's Allow, its add taken
/// and reported.
fn with_goal_from(line: &str, set: &str) -> (Rc<FakeHost>, Shell) {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    host.calls.borrow_mut().push_back(call(set));
    let asked = shell.eval(line);
    assert!(asked.text.contains("goal_set(1)"), "{asked:?}");
    let once = host.mint(1, "goal_set(1)");
    let set = shell.eval(&format!("answer 1 allow once={once}"));
    assert!(set.text.starts_with("Goal 1 set"), "{set:?}");
    assert!(step(&mut shell, GOALS, "next").starts_with("ok #1 goal-add 1"));
    step(&mut shell, GOALS, "report 1 ok");
    (host, shell)
}

fn with_goal() -> (Rc<FakeHost>, Shell) {
    with_goal_from("keep tidying the files in notes/q3", SET)
}

/// The person's Allow on the card `asked` opened, for its call `call`.
fn allow(host: &FakeHost, shell: &mut Shell, asked: &Reply, call: &str) -> Reply {
    let id = asked.confirm.expect("a card");
    let once = host.mint(id, call);
    shell.eval(&format!("answer {id} allow once={once}"))
}

#[test]
fn extend_asks_with_what_it_adds_and_its_allow_queues_it_for_goals() {
    let (host, mut shell) = with_goal();
    host.calls.borrow_mut().push_back(call(
        r#"{"name":"goal_extend","arguments":{"id":1,"steps":5,"wall":"1h"}}"#,
    ));
    let asked = shell.eval("give goal 1 five more steps and another hour");
    let menu = termcore::menu::Menu::decode(&asked.to_wire()).expect("a card");
    assert_eq!(
        menu.question(),
        "Give goal 1 5 more steps, 1h more time, with goal_extend(1)? Type show to see them",
        "{asked:?}"
    );
    // `show` gives the budget before and after.
    let shown = shell.eval("show");
    assert!(
        shown.text.contains("steps 10 to 15") && shown.text.contains("time 2h to 3h"),
        "{shown:?}"
    );
    // Nothing is queued before the yes.
    assert_eq!(step(&mut shell, GOALS, "next"), "ok none");
    let done = allow(&host, &mut shell, &asked, "goal_extend(1)");
    assert!(done.text.starts_with("Goal 1 given more"), "{done:?}");
    assert_eq!(
        step(&mut shell, GOALS, "next"),
        "ok #2 goal-extend 1 5 0 3600000 -"
    );
    let entry = shell.log.get(shell.log.last_id()).unwrap();
    assert_eq!(entry.changes[0].action, "goal_extend");
    assert_eq!(entry.changes[0].after, "15 steps, 5000 tokens, 3h");
}

#[test]
fn extend_names_a_later_deadline_and_refuses_one_not_later() {
    let (host, mut shell) = with_goal();
    host.calls.borrow_mut().push_back(call(
        r#"{"name":"goal_extend","arguments":{"id":1,"by":"3h"}}"#,
    ));
    let asked = shell.eval("give goal 1 more time, until three hours from now");
    assert!(
        asked
            .text
            .contains("a deadline 3h from now, with goal_extend(1)?"),
        "{asked:?}"
    );
    let done = allow(&host, &mut shell, &asked, "goal_extend(1)");
    assert!(done.ok, "{done:?}");
    let queued = step(&mut shell, GOALS, "next");
    let rest = queued.strip_prefix("ok #2 goal-extend ").expect(&queued);
    let (goal, more, by) = goalcore::queue::parse_extend(rest).expect(rest);
    assert_eq!((goal, more), (1, goalcore::Budget::NONE));
    assert!(by.is_some());
    // A deadline sooner than the one it has now asks nothing.
    host.calls.borrow_mut().push_back(call(
        r#"{"name":"goal_extend","arguments":{"id":1,"by":"1h"}}"#,
    ));
    let sooner = shell.eval("give goal 1 more time, until an hour from now");
    assert!(
        !sooner.ok && sooner.text.contains("later than that already"),
        "{sooner:?}"
    );
    assert!(shell.pending.is_none());
}

#[test]
fn extend_that_adds_nothing_or_a_time_not_written_by_code_is_refused() {
    for json in [
        r#"{"name":"goal_extend","arguments":{"id":1}}"#,
        r#"{"name":"goal_extend","arguments":{"id":1,"wall":"soon"}}"#,
        r#"{"name":"goal_extend","arguments":{"id":1,"by":"tonight"}}"#,
    ] {
        let (host, mut shell) = with_goal();
        host.calls.borrow_mut().push_back(call(json));
        let reply = shell.eval("give goal 1 more time");
        assert!(
            !reply.ok && reply.text.starts_with("not extended"),
            "{json}: {reply:?}"
        );
        assert!(shell.pending.is_none(), "{json}");
    }
    // A goal that is not set, or was cancelled, is not extended.
    let (host, mut shell) = with_goal();
    host.calls.borrow_mut().push_back(call(
        r#"{"name":"goal_extend","arguments":{"id":7,"steps":2}}"#,
    ));
    let none = shell.eval("give goal 7 two more steps");
    assert!(!none.ok && none.text.contains("no goal 7"), "{none:?}");
}

#[test]
fn no_agent_and_no_goal_extends_a_goal() {
    let (_, mut shell) = with_goal();
    let json = r#"{"name":"goal_extend","arguments":{"id":1,"steps":50}}"#;
    // goals holds no grant to goal_extend: its own step under goal 1 is refused.
    let own = step(&mut shell, GOALS, &format!("goal=1 {json}"));
    assert!(own.starts_with("err refused"), "{own}");
    assert!(
        !agentid::goalgrant::PERMISSION_ROWS.is_empty()
            && agentid::goalgrant::PERMISSION_ROWS.contains(&"goal_extend")
    );
    let _ = PERSON_ONLY;
    assert_eq!(step(&mut shell, GOALS, "next"), "ok none");
}

#[test]
fn a_goal_runs_up_to_500_steps_with_check_ins_from_now() {
    assert_eq!(
        agentabi::MAX_STEPS,
        i64::from(goalcore::MAX_STEPS),
        "the row and goalcore hold the same most"
    );
    let set = r#"{"name":"goal_set","arguments":{"text":"tidy the files in notes/q3","steps":500,"tokens":5000,"wall":"1d","checkins":["2h","6h"]}}"#;
    let (_, mut shell) = with_goal_from("keep tidying the files in notes/q3 all day", set);
    // The goal's file, as goals took it: 500 steps and two check-ins.
    let host = FakeHost::new();
    let mut fresh = super::shell(&host);
    host.calls.borrow_mut().push_back(call(set));
    fresh.eval("keep tidying the files in notes/q3 all day");
    let once = host.mint(1, "goal_set(1)");
    fresh.eval(&format!("answer 1 allow once={once}"));
    let next = step(&mut fresh, GOALS, "next");
    let file = next.split_once('\n').unwrap().1;
    let goals = goalcore::Goals::parse(file).expect("a kai-goals 1 file");
    let goal = goals.get(1).unwrap();
    assert_eq!(goal.budget.steps, 500);
    assert_eq!(goal.checkins.len(), 2);
    assert_eq!(goal.checkins[1] - goal.checkins[0], 4 * 3_600_000);
    let _ = step(&mut shell, GOALS, "next");
}

#[test]
fn a_check_in_not_written_by_code_or_out_of_order_refuses_the_goal() {
    for checkins in [r#"["soon"]"#, r#"["6h","2h"]"#, r#"["3h"]"#] {
        let host = FakeHost::new();
        let mut shell = shell(&host);
        let set = format!(
            r#"{{"name":"goal_set","arguments":{{"text":"tidy notes/q3","steps":3,"tokens":100,"wall":"2h","by":"2h","checkins":{checkins}}}}}"#
        );
        host.calls.borrow_mut().push_back(call(&set));
        let reply = shell.eval("keep tidying the files in notes/q3");
        assert!(
            !reply.ok && reply.text.starts_with("no goal set"),
            "{checkins}: {reply:?}"
        );
        assert!(shell.pending.is_none(), "{checkins}");
    }
}

/// Goal 1 set to create notes in notes/q3, and `n` of its steps run.
fn with_steps(n: usize) -> (Rc<FakeHost>, Shell, Vec<u64>) {
    let set = r#"{"name":"goal_set","arguments":{"text":"create notes in notes/q3","steps":10,"tokens":5000,"wall":"2h"}}"#;
    let (host, mut shell) = with_goal_from("keep creating notes in notes/q3", set);
    let mut entries = Vec::new();
    for at in 0..n {
        let json = format!(
            r#"goal=1 {{"name":"fs_create","arguments":{{"path":"notes/q3/{at}.txt","text":"n"}}}}"#
        );
        // A step that writes asks on the person's card, which they allow.
        let asked = step(&mut shell, GOALS, &json);
        assert!(asked.starts_with("ok asked "), "{asked}");
        let card = shell.eval_console(termcore::menu::TAKE_CARD);
        let menu = termcore::menu::Menu::decode(&card.to_wire()).expect("the step's card");
        let once = host.mint(menu.id, menu.call());
        let ran = shell.eval_console(&format!("answer {} allow once={once}", menu.id));
        assert!(ran.ok, "{ran:?}");
        let told = step(&mut shell, GOALS, &format!("wait {}", menu.id));
        assert!(told.starts_with(&format!("ok ran #{}", menu.id)), "{told}");
        entries.push(menu.id);
    }
    (host, shell, entries)
}

fn cancel(host: &FakeHost, shell: &mut Shell) -> Reply {
    host.calls
        .borrow_mut()
        .push_back(call(r#"{"name":"goal_cancel","arguments":{"id":1}}"#));
    let asked = shell.eval("cancel goal 1");
    allow(host, shell, &asked, "goal_cancel(1)")
}

#[test]
fn a_cancel_asks_on_a_second_card_to_undo_the_goals_steps_and_allow_undoes_them() {
    let (host, mut shell, entries) = with_steps(2);
    let second = cancel(&host, &mut shell);
    // The cancel stands before the second card is answered.
    assert!(shell.roster.goal_rows(1).is_none());
    let menu = termcore::menu::Menu::decode(&second.to_wire()).expect("the second card");
    assert_eq!(
        menu.question(),
        "Goal 1 cancelled. Undo its 2 steps, newest first, with goal_undo_steps(1)?"
    );
    assert_eq!(menu.call(), "goal_undo_steps(1)");
    assert!(host.files.borrow().contains_key("notes/q3/1.txt"));
    let undone = allow(&host, &mut shell, &second, "goal_undo_steps(1)");
    assert_eq!(
        undone.text, "Undid goal 1's 2 steps, newest first",
        "{undone:?}"
    );
    for entry in &entries {
        assert!(!shell.log.get(*entry).unwrap().live(), "#{entry}");
    }
    assert!(!host.files.borrow().contains_key("notes/q3/0.txt"));
    assert!(!host.files.borrow().contains_key("notes/q3/1.txt"));
}

#[test]
fn deny_on_the_second_card_leaves_the_steps_and_no_steps_ask_nothing() {
    let (host, mut shell, entries) = with_steps(1);
    let second = cancel(&host, &mut shell);
    let id = second.confirm.expect("the second card");
    let denied = shell.eval(&format!("answer {id} deny"));
    assert_eq!(denied.text, format!("script {id} not run"), "{denied:?}");
    assert!(shell.log.get(entries[0]).unwrap().live());
    assert!(host.files.borrow().contains_key("notes/q3/0.txt"));
    // A goal whose steps made nothing live: the cancel is all.
    let (host, mut shell, _) = with_steps(0);
    let done = cancel(&host, &mut shell);
    assert_eq!(done.confirm, None, "{done:?}");
    assert!(done.text.starts_with("Goal 1 cancelled"), "{done:?}");
}

#[test]
fn the_second_cards_call_is_no_row_and_a_model_naming_it_is_refused() {
    assert!(agentabi::find(&agentabi::ROWS, crate::goalundo::UNDO_STEPS).is_none());
    assert!(agentabi::find(&agentabi::BOUND, crate::goalundo::UNDO_STEPS).is_none());
    let (host, mut shell, entries) = with_steps(1);
    host.calls
        .borrow_mut()
        .push_back(call(r#"{"name":"goal_undo_steps","arguments":{"id":1}}"#));
    let reply = shell.eval("undo goal 1's steps");
    assert!(!reply.ok, "{reply:?}");
    assert!(shell.pending.is_none(), "{reply:?}");
    assert!(shell.log.get(entries[0]).unwrap().live());
    // goals' own step naming it is refused too.
    let own = step(
        &mut shell,
        GOALS,
        r#"goal=1 {"name":"goal_undo_steps","arguments":{"id":1}}"#,
    );
    assert!(own.starts_with("err"), "{own}");
    assert!(shell.log.get(entries[0]).unwrap().live());
}

#[test]
fn an_extend_past_goal_sets_own_limits_is_refused_before_any_ask() {
    for (json, why) in [
        // 10 steps now: 491 more is 501.
        (
            r#"{"name":"goal_extend","arguments":{"id":1,"steps":491}}"#,
            "runs at most 500 steps",
        ),
        // 5000 tokens now: 195001 more is 200001.
        (
            r#"{"name":"goal_extend","arguments":{"id":1,"tokens":195001}}"#,
            "spends at most 200000 tokens",
        ),
        (
            r#"{"name":"goal_extend","arguments":{"id":1,"wall":"30d"}}"#,
            "takes at most 30 days",
        ),
    ] {
        let (host, mut shell) = with_goal();
        host.calls.borrow_mut().push_back(call(json));
        let reply = shell.eval("give goal 1 more of everything");
        assert_eq!(reply.text, format!("not extended: a goal {why}"), "{json}");
        assert!(shell.pending.is_none(), "{json}");
    }
    // Up to the limit is asked.
    let (host, mut shell) = with_goal();
    host.calls.borrow_mut().push_back(call(
        r#"{"name":"goal_extend","arguments":{"id":1,"steps":490,"tokens":195000}}"#,
    ));
    let asked = shell.eval("give goal 1 as much as it may have");
    assert!(asked.text.contains("goal_extend(1)"), "{asked:?}");
}

#[test]
fn a_goals_own_step_never_extends_or_resumes_its_goal() {
    let (_, mut shell) = with_goal();
    step(&mut shell, GOALS, "goal=1 stopped paused-steps");
    for json in [
        r#"{"name":"goal_extend","arguments":{"id":1,"steps":5}}"#,
        r#"{"name":"goal_resume","arguments":{"id":1}}"#,
    ] {
        let own = step(&mut shell, GOALS, &format!("goal=1 {json}"));
        assert!(own.starts_with("err refused"), "{json}: {own}");
        assert!(shell.pending.is_none(), "{json}");
    }
    assert_eq!(step(&mut shell, GOALS, "next"), "ok none");
}
