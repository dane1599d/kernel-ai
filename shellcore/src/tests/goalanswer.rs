//! `goal_answer` (G3): the person's answer to the question a goal waits on. Their
//! own typed line runs with no card; Kai's call asks, with the exact words, and
//! runs only on the person's Allow. The answer is queued for `goals`, and the
//! entry's undo pauses the goal.

use super::agentstep::step;
use super::*;

const GOALS: u64 = 2;
const SET: &str = r#"{"name":"goal_set","arguments":{"text":"tidy the files in notes/q3","steps":10,"tokens":5000,"wall":"2h"}}"#;
const ANSWER: &str =
    r#"{"name":"goal_answer","arguments":{"id":1,"text":"the reports are in notes/q3"}}"#;
const QUESTION: &str = "Which folder holds the reports?";

fn call(json: &str) -> Result<Call, ActError> {
    Ok(llmproto::act::parse(json).unwrap())
}

/// `goal_list`'s answer, for a line the model reads as that call.
fn listed(host: &FakeHost, shell: &mut Shell) -> String {
    host.calls
        .borrow_mut()
        .push_back(call(r#"{"name":"goal_list","arguments":{}}"#));
    shell.eval("show my goals").text
}

/// Kai's `goal_answer` call, as the card names it.
const CALL: &str = r#"goal_answer(1, "the reports are in notes/q3")"#;

/// Goal 1 set and taken by `goals`, which then says it waits on `QUESTION`.
fn waiting_goal() -> (Rc<FakeHost>, Shell) {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    host.calls.borrow_mut().push_back(call(SET));
    let asked = shell.eval("keep tidying the files in notes/q3");
    assert!(asked.text.contains("goal_set(1)"), "{asked:?}");
    let once = host.mint(1, "goal_set(1)");
    shell.eval(&format!("answer 1 allow once={once}"));
    assert!(step(&mut shell, GOALS, "next").starts_with("ok #1 goal-add 1"));
    step(&mut shell, GOALS, "report 1 ok");
    assert_eq!(
        step(&mut shell, GOALS, &format!("asking 1 {QUESTION}")),
        "ok noted"
    );
    (host, shell)
}

#[test]
fn a_question_is_listed_as_waiting_and_only_goals_may_tell_it() {
    let (host, mut shell) = waiting_goal();
    assert!(listed(&host, &mut shell).contains("goal 1 waiting"));
    let (_, mut other, badge) = super::agentstep::with_agent();
    assert!(
        step(&mut other, badge, "asking 1 hello").starts_with("err only the goals agent"),
        "an agent's word is not goals'"
    );
    assert!(step(&mut shell, GOALS, "asking 9 hello").starts_with("err no goal 9"));
    // `-` is nothing to answer.
    step(&mut shell, GOALS, "asking 1 -");
    let none = shell.eval("goal_answer 1 anything");
    assert!(
        !none.ok && none.text.contains("not waiting for an answer"),
        "{none:?}"
    );
}

#[test]
fn the_persons_own_line_answers_with_no_card_and_queues_it_for_goals() {
    let (_, mut shell) = waiting_goal();
    let done = shell.eval("goal_answer 1 the reports are in notes/q3");
    assert!(
        done.ok && done.text.starts_with("Done: goal 1 has your answer"),
        "{done:?}"
    );
    assert!(
        shell.pending.is_none() && !shell.desk_ask_waiting(),
        "a card"
    );
    assert_eq!(
        step(&mut shell, GOALS, "next"),
        "ok #2 goal-answer 1 the reports are in notes/q3"
    );
    let entry = shell.log.get(shell.log.last_id()).unwrap();
    assert_eq!(entry.changes[0].action, "goal_answer");
    assert_eq!(entry.changes[0].owner, "goals");
    assert_eq!(entry.consent, "typed");
    // The question is answered once: a second line has nothing to answer.
    let again = shell.eval("goal_answer 1 or here");
    assert!(!again.ok && again.text.contains("not waiting"), "{again:?}");
}

#[test]
fn the_undo_of_an_answer_pauses_the_goal() {
    let (_, mut shell) = waiting_goal();
    shell.eval("goal_answer 1 the reports are in notes/q3");
    step(&mut shell, GOALS, "next");
    step(&mut shell, GOALS, "report 2 ok");
    let undone = shell.eval("undo");
    assert!(undone.ok, "{undone:?}");
    assert_eq!(step(&mut shell, GOALS, "next"), "ok #3 goal-pause 1");
}

#[test]
fn kais_call_asks_with_the_goal_the_question_and_the_exact_words_and_runs_only_on_allow() {
    let (host, mut shell) = waiting_goal();
    host.calls.borrow_mut().push_back(call(ANSWER));
    let asked = shell.eval("answer goal 1: the reports are in notes/q3");
    let menu = termcore::menu::Menu::decode(&asked.to_wire()).expect("a card");
    let question = menu.question();
    // The card has room for the call with the exact words and a cut of the
    // goal's name and question; `show` has all of them.
    for part in ["Goal 1", "tidy the", "Which folder", CALL] {
        assert!(question.contains(part), "{part}: {question}");
    }
    let shown = shell.eval("show").text;
    for part in [
        "tidy the files in notes/q3",
        QUESTION,
        "the reports are in notes/q3",
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    assert!(question.len() <= termcore::menu::MAX_TEXT, "{question}");
    // Nothing is queued before the yes.
    assert_eq!(step(&mut shell, GOALS, "next"), "ok none");
    let id = asked.confirm.expect("a card");
    let once = host.mint(id, CALL);
    let done = shell.eval(&format!("answer {id} allow once={once}"));
    assert!(done.ok, "{done:?}");
    assert_eq!(
        step(&mut shell, GOALS, "next"),
        "ok #2 goal-answer 1 the reports are in notes/q3"
    );
    assert_eq!(shell.log.get(shell.log.last_id()).unwrap().consent, "yes");
}

#[test]
fn a_no_leaves_the_goal_waiting_and_queues_nothing() {
    let (host, mut shell) = waiting_goal();
    host.calls.borrow_mut().push_back(call(ANSWER));
    let asked = shell.eval("answer goal 1: the reports are in notes/q3");
    let id = asked.confirm.expect("a card");
    let once = host.mint(id, CALL);
    let denied = shell.eval(&format!("answer {id} deny once={once}"));
    assert!(!denied.text.contains("Done"), "{denied:?}");
    assert_eq!(step(&mut shell, GOALS, "next"), "ok none");
    assert!(listed(&host, &mut shell).contains("goal 1 waiting"));
}

#[test]
fn words_the_card_cannot_show_as_they_are_are_not_asked() {
    let (host, mut shell) = waiting_goal();
    for text in [String::from(r#"say "hi""#), "x".repeat(130)] {
        let json = format!(
            r#"{{"name":"goal_answer","arguments":{{"id":1,"text":{}}}}}"#,
            serde_json::to_string(&text).unwrap()
        );
        host.calls.borrow_mut().push_back(call(&json));
        let reply = shell.eval("answer goal 1: whatever");
        assert!(
            !reply.ok && reply.text.starts_with("not answered:"),
            "{text:?}: {reply:?}"
        );
        assert!(shell.pending.is_none(), "{text:?}");
    }
}

#[test]
fn no_agent_answers_for_the_person_and_goals_holds_no_grant_to_it() {
    let (_, mut shell) = waiting_goal();
    let own = step(&mut shell, GOALS, &format!("goal=1 {ANSWER}"));
    assert!(own.starts_with("err refused"), "{own}");
    assert!(agentid::goalgrant::PERMISSION_ROWS.contains(&"goal_answer"));
    assert_eq!(step(&mut shell, GOALS, "next"), "ok none");
}
