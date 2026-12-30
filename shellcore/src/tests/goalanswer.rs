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

fn kais_answer(host: &FakeHost, text: &str) -> String {
    format!(r#"{{"name":"goal_answer","arguments":{{"id":1,"text":"{text}"}}}}"#)
        .tap(|json| host.calls.borrow_mut().push_back(call(json)))
}

trait Tap {
    fn tap(self, f: impl FnOnce(&Self)) -> Self;
}

impl Tap for String {
    fn tap(self, f: impl FnOnce(&Self)) -> Self {
        f(&self);
        self
    }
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
    for part in ["Goal 1", "tidy the files", "Which folder", CALL] {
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
fn a_yes_on_an_old_card_does_not_answer_a_newer_question() {
    let (host, mut shell) = waiting_goal();
    host.calls.borrow_mut().push_back(call(ANSWER));
    let asked = shell.eval("answer goal 1: the reports are in notes/q3");
    let id = asked.confirm.expect("a card");
    // The goal asks something else before the person's Allow.
    step(&mut shell, GOALS, "asking 1 Which year?");
    let once = host.mint(id, CALL);
    let late = shell.eval(&format!("answer {id} allow once={once}"));
    assert!(
        !late.ok
            && late
                .text
                .contains("now asks something else; nothing was answered"),
        "{late:?}"
    );
    assert_eq!(step(&mut shell, GOALS, "next"), "ok none");
    // It still waits, on the new question.
    assert!(listed(&host, &mut shell).contains("goal 1 waiting"));
}

#[test]
fn a_goal_waiting_on_a_question_cannot_be_paused_and_an_undo_after_a_new_question_is_refused() {
    let (host, mut shell) = waiting_goal();
    host.calls
        .borrow_mut()
        .push_back(call(r#"{"name":"goal_pause","arguments":{"id":1}}"#));
    let pause = shell.eval("please pause it for now");
    assert!(
        !pause.ok
            && pause
                .text
                .contains("waits for your answer, so it cannot be paused"),
        "{pause:?}"
    );
    assert_eq!(step(&mut shell, GOALS, "next"), "ok none");
    // Answered, then asked again: the answer's undo (a pause) is refused too.
    shell.eval("goal_answer 1 the reports are in notes/q3");
    step(&mut shell, GOALS, "next");
    step(&mut shell, GOALS, "report 2 ok");
    step(&mut shell, GOALS, "asking 1 Which year?");
    let undone = shell.eval("undo");
    assert!(
        !undone.ok && undone.text.contains("waits for your answer"),
        "{undone:?}"
    );
    assert_eq!(step(&mut shell, GOALS, "next"), "ok none");
}

#[test]
fn a_goal_the_person_paused_takes_no_answer_until_resumed() {
    let (host, mut shell) = waiting_goal();
    step(&mut shell, GOALS, "asking 1 -");
    host.calls
        .borrow_mut()
        .push_back(call(r#"{"name":"goal_pause","arguments":{"id":1}}"#));
    let paused = shell.eval("please pause it for now");
    assert!(paused.text.starts_with("Done: goal 1 paused"), "{paused:?}");
    step(&mut shell, GOALS, "next");
    step(&mut shell, GOALS, "report 2 ok");
    step(&mut shell, GOALS, &format!("asking 1 {QUESTION}"));
    let typed = shell.eval("goal_answer 1 the reports are in notes/q3");
    assert!(
        !typed.ok && typed.text.contains("is paused; resume it first"),
        "{typed:?}"
    );
}

#[test]
fn the_card_keeps_the_name_and_the_question_and_refuses_words_past_what_fits_plainly() {
    let (host, mut shell) = waiting_goal();
    let mut most = 0;
    for n in 1..=goalcore::MAX_ANSWER {
        let text = "a".repeat(n);
        kais_answer(&host, &text);
        let reply = shell.eval("answer goal 1: whatever");
        match reply.confirm {
            Some(_) => {
                // Every card that fits keeps the goal's name and its question.
                let menu = termcore::menu::Menu::decode(&reply.to_wire()).expect("a card");
                let question = menu.question();
                assert!(
                    question.contains("Goal 1 \"tidy the files in...\"")
                        && question.contains("asks \"Which folder hold...\""),
                    "{n}: {question}"
                );
                assert!(question.contains(&text), "{n}: {question}");
                assert_eq!(most, n - 1, "a gap at {n}");
                most = n;
            }
            None => {
                assert!(
                    reply.text.contains(&format!(
                        "too long for the card (at most {most} characters here)"
                    )) && reply.text.contains("type goal_answer 1"),
                    "{n}: {reply:?}"
                );
            }
        }
    }
    assert!((30..120).contains(&most), "{most}");
    // Quote marks have their own reason.
    host.calls.borrow_mut().push_back(call(
        r#"{"name":"goal_answer","arguments":{"id":1,"text":"say 'hi' \"now\""}}"#,
    ));
    let quoted = shell.eval("answer goal 1: whatever");
    assert!(
        quoted
            .text
            .contains("cannot show quote marks or backslashes"),
        "{quoted:?}"
    );
}

#[test]
fn words_that_would_change_on_the_way_are_refused_with_a_reason_on_both_paths() {
    let (host, mut shell) = waiting_goal();
    for text in ["caf\u{e9} stop".to_string(), "x".repeat(161)] {
        let typed = shell.eval(&format!("goal_answer 1 {text}"));
        assert!(
            !typed.ok && typed.text.contains("would change on the way"),
            "{typed:?}"
        );
    }
    let json = format!(
        r#"{{"name":"goal_answer","arguments":{{"id":1,"text":"{}"}}}}"#,
        "caf\u{e9}"
    );
    host.calls.borrow_mut().push_back(call(&json));
    let kai = shell.eval("answer goal 1: whatever");
    assert!(kai.text.contains("would change on the way"), "{kai:?}");
    assert_eq!(step(&mut shell, GOALS, "next"), "ok none");
    // 160 plain characters pass whole.
    let whole = shell.eval(&format!("goal_answer 1 {}", "x".repeat(160)));
    assert!(whole.ok, "{whole:?}");
    let queued = step(&mut shell, GOALS, "next");
    assert_eq!(queued, format!("ok #2 goal-answer 1 {}", "x".repeat(160)));
}

#[test]
fn a_call_from_a_turn_that_read_content_asks_too_and_a_no_agent_reaches_the_person_only_guard() {
    let (host, mut shell) = waiting_goal();
    host.calls.borrow_mut().push_back(call(ANSWER));
    shell.steered = Some("note");
    let asked = shell.eval("answer goal 1: the reports are in notes/q3");
    shell.steered = None;
    assert!(asked.confirm.is_some(), "{asked:?}");
    assert_eq!(step(&mut shell, GOALS, "next"), "ok none");
    // An agent acting under a goal's ceiling reaches the row and is refused by it.
    let goals = shell.roster.caller(2).unwrap();
    let admitted = shell
        .roster
        .admit_for_goal_in(&goals, 1, "fs_list", &agentabi::ROWS)
        .unwrap();
    shell.acting = Some(admitted);
    let decision = agentabi::consent::Decision {
        tier: agentabi::Tier::Ask,
        why: agentabi::consent::Why::Added,
    };
    let values = [("id", String::from("1")), ("text", String::from("x"))];
    let refused = shell.goal_call(9, "answer", "goal_answer", &values, decision);
    shell.acting = None;
    assert_eq!(refused, Reply::err(crate::goalrows::PERSON_ONLY));
    assert!(agentid::goalgrant::PERMISSION_ROWS.contains(&"goal_answer"));
    assert_eq!(step(&mut shell, GOALS, "next"), "ok none");
}
