//! r236's fixes to G2: the shell's copy of a goal follows goals' report, a
//! person's pause makes a stop theirs, cancel-and-undo stops at an undo that
//! asks, and every card face carries its amounts within the card.

use super::agentstep::step;
use super::*;

const GOALS: u64 = 2;
const SET: &str = r#"{"name":"goal_set","arguments":{"text":"tidy the files in notes/q3","steps":10,"tokens":5000,"wall":"2h"}}"#;
const RR: &str = r#"{"name":"set_policy","arguments":{"name":"round-robin"}}"#;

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
    host.calls
        .borrow_mut()
        .push_back(call(r#"{"name":"goal_resume","arguments":{"id":1}}"#));
    shell.eval("resume goal 1")
}

fn allow(host: &FakeHost, shell: &mut Shell, asked: &Reply) -> Reply {
    let id = asked.confirm.expect("a card");
    let once = host.mint(id, "goal_extend(1)");
    shell.eval(&format!("answer {id} allow once={once}"))
}

#[test]
fn an_extend_goals_refuses_puts_the_goal_back_with_its_resume_card() {
    let (host, mut shell) = with_goal();
    step(&mut shell, GOALS, "goal=1 stopped paused-steps");
    let first = resume(&host, &mut shell);
    assert!(allow(&host, &mut shell, &first).ok);
    // goals refuses the give (no room for one more active goal).
    let taken = step(&mut shell, GOALS, "next");
    assert!(taken.starts_with("ok #2 goal-extend 1"), "{taken}");
    step(&mut shell, GOALS, "report 2 err too many goals are active");
    assert!(shell.goal_book_list().contains("goal 1 stopped"));
    // The resume asks again, from the budget it had: 10 steps, not 20.
    let again = resume(&host, &mut shell);
    let menu = termcore::menu::Menu::decode(&again.to_wire()).expect("the card again");
    assert_eq!(
        menu.question(),
        "Out of steps. Give with goal_extend(1): steps +10 to 20?"
    );
    // A give goals reports done keeps the new budget.
    assert!(allow(&host, &mut shell, &again).ok);
    step(&mut shell, GOALS, "next");
    step(&mut shell, GOALS, "report 3 ok\ngoal 1 active 10/20");
    let kept = shell.goal_book.goal(1).unwrap();
    assert_eq!((kept.budget.steps, kept.stop.is_empty()), (20, true));
}

#[test]
fn a_persons_pause_of_a_stopped_goal_makes_it_theirs() {
    let (host, mut shell) = with_goal();
    step(&mut shell, GOALS, "goal=1 stopped paused-steps");
    host.calls
        .borrow_mut()
        .push_back(call(r#"{"name":"goal_pause","arguments":{"id":1}}"#));
    assert!(shell.eval("please pause goal 1 for now").ok);
    assert_eq!(step(&mut shell, GOALS, "next"), "ok #2 goal-pause 1");
    assert!(shell.goal_book_list().contains("goal 1 paused"));
    // Its resume is the person's plain one, never an extend.
    let resumed = resume(&host, &mut shell);
    assert!(
        resumed.text.contains("goal_resume(1)") && !resumed.text.contains("goal_extend"),
        "{resumed:?}"
    );
}

#[test]
fn cancel_and_undo_stops_at_an_undo_that_asks_and_counts_only_what_was_undone() {
    let (host, mut shell) = with_goal();
    host.calls.borrow_mut().push_back(call(RR));
    assert!(shell.eval("switch to round robin scheduling now").ok);
    let entry = shell.log.last_id();
    shell.goal_book.stepped(1, entry);
    // What the undo puts back changed since: it asks, and the loop stops there.
    host.policy.set(Some(kabi::policy::INTERACTIVE));
    let reply = shell.goal_steps_undone(1, &[entry]);
    assert!(
        reply
            .text
            .starts_with(&format!("Undid 0 of goal 1's 1 steps; #{entry} asks: ")),
        "{reply:?}"
    );
    assert!(reply.text.contains("put"), "{reply:?}");
    assert_eq!(shell.undo_asking, Some(entry));
}

#[test]
fn every_face_carries_its_amounts_within_the_card() {
    use crate::goalextend::gives;
    use goalcore::Budget;
    let max = Budget {
        steps: 500,
        tokens: 200_000,
        wall_ms: goalcore::MAX_WALL_MS,
    };
    let call = "goal_extend(1099511627776)";
    let face = gives(call, (max, max), Some((goalcore::MAX_WALL_MS, 0)), false);
    assert!(
        face.len() <= termcore::menu::MAX_TEXT,
        "{} {face}",
        face.len()
    );
    assert!(face.contains("steps +500 to 500") && face.contains("deadline in 30d"));
    let face = gives(call, (max, max), None, true);
    assert!(
        face.len() <= termcore::menu::MAX_TEXT,
        "{} {face}",
        face.len()
    );
    assert!(face.contains("time 30d from now"), "{face}");
    assert_eq!(
        agentabi::MAX_TOKENS,
        i64::try_from(goalcore::MAX_GOAL_TOKENS).unwrap(),
        "goalcore holds tokens to goal_set's most"
    );
    // A resume names what ran out in front when that fits, and drops only
    // that when it does not.
    let gives = gives(call, (max, max), None, true);
    let reasons = "steps, tokens and time";
    assert_eq!(crate::goalresume::face(reasons, &gives), gives);
    let short = "Give with goal_extend(1): steps +10 to 20?";
    assert_eq!(
        crate::goalresume::face("steps", short),
        format!("Out of steps. {short}")
    );
}
