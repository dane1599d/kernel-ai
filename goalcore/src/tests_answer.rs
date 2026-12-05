//! The person's answer to a goal's question: kept on the goal until the planner
//! has been given it, told to the planner in their words, written to the file and
//! read back, and carried by the queue's command.

use super::*;
use crate::planner::plan_line;
use crate::queue;
use alloc::format;
use alloc::string::String;
use alloc::vec;

const T0: u64 = 1_000_000;

fn spec() -> Spec {
    Spec {
        text: String::from("draft the quarterly report"),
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

fn asked() -> Goal {
    let mut goal = Goal::from_spec(1, spec(), T0);
    goal.start(T0).unwrap();
    goal.clarify("Which folder holds the reports?").unwrap();
    goal
}

#[test]
fn an_answer_frees_the_goal_and_waits_on_it_for_the_planner() {
    let mut goal = asked();
    goal.answered("  the\treports folder \u{e9}").unwrap();
    assert_eq!((goal.state, goal.waiting.is_none()), (State::Active, true));
    let answer = goal.answer.as_ref().unwrap();
    assert_eq!(answer.question, "Which folder holds the reports?");
    // One printable line: the tab and the accented letter are no words.
    assert_eq!(answer.text, "the?reports folder ?");
}

#[test]
fn an_answer_with_no_words_is_no_answer_and_the_goal_goes_on_waiting() {
    let mut goal = asked();
    assert_eq!(goal.answered(" \n\t "), Err(Refusal::EmptyAnswer));
    assert_eq!(goal.state, State::Waiting);
    assert!(goal.answer.is_none());
}

#[test]
fn the_planners_line_tells_the_question_and_the_answer_in_their_words() {
    let mut goal = asked();
    goal.answered("the reports folder").unwrap();
    let line = plan_line(&goal);
    assert!(
        line.ends_with(
            "\nyou asked: Which folder holds the reports?\nthe person answered: the reports folder"
        ),
        "{line}"
    );
    // An answer at its longest, with the rest at its longest, still fits what
    // llm keeps of a line.
    let mut goal = asked();
    goal.answered(&"x".repeat(MAX_ANSWER)).unwrap();
    assert!(plan_line(&goal).len() <= 512, "{}", plan_line(&goal).len());
}

#[test]
fn a_goal_with_no_answer_has_the_line_it_had() {
    let goal = asked();
    assert!(!plan_line(&goal).contains("answered"));
}

#[test]
fn an_answer_kept_writes_to_the_file_and_reads_back_byte_for_byte() {
    let mut goals = Goals::new();
    let id = goals.set(spec(), T0).unwrap();
    goals.approve(id, T0).unwrap();
    {
        let goal = goals.get_mut(id).unwrap();
        goal.clarify("Which folder holds the reports?").unwrap();
        goal.answered("the reports folder").unwrap();
    }
    let text = goals.to_text();
    assert!(
        text.contains("\nanswer\tWhich folder holds the reports?\tthe reports folder\n"),
        "{text}"
    );
    let back = Goals::parse(&text).unwrap();
    assert_eq!(back.to_text(), text);
    assert_eq!(back.get(id).unwrap().answer, goals.get(id).unwrap().answer);
}

#[test]
fn the_queued_answer_reads_back_and_refuses_what_it_did_not_write() {
    let line = queue::answer(3, "the reports folder");
    assert_eq!(line, "goal-answer 3 the reports folder");
    let rest = line.strip_prefix("goal-answer ").unwrap();
    assert_eq!(queue::parse_answer(rest), Some((3, "the reports folder")));
    for bad in ["3", "3 ", "03 x", "x y", "3 \t", "3 caf\u{e9}"] {
        assert_eq!(queue::parse_answer(bad), None, "{bad:?}");
    }
    assert_eq!(
        queue::parse_answer(&format!("3 {}", "y".repeat(MAX_ANSWER + 1))),
        None
    );
    assert!(queue::parse_answer(&format!("3 {}", "y".repeat(MAX_ANSWER))).is_some());
}
