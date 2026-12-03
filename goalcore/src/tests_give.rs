//! `goal_extend`'s approved give ([`Goals::give`]): more budget and a later
//! deadline, all or nothing, whatever stopped the goal.

use super::*;
use alloc::string::String;
use alloc::vec;

const HOUR: u64 = 3_600_000;
const T0: u64 = 1_000_000;

fn spec() -> Spec {
    Spec {
        text: String::from("sort the notes"),
        by_ms: Some(T0 + 8 * HOUR),
        scope: Scope {
            rows: vec![String::from("fs_list")],
            folders: vec![],
        },
        budget: Budget {
            steps: 1,
            tokens: 10_000,
            wall_ms: 10 * HOUR,
        },
        checkins: vec![],
        away_ok: true,
    }
}

struct RunAll;

impl Door for RunAll {
    fn tier(&self, _step: &Step) -> Tier {
        Tier::Run
    }
}

fn list() -> Step {
    Step {
        row: String::from("fs_list"),
        targets: vec![],
        tokens_est: 100,
        call: (),
    }
}

fn steps(n: u32) -> Budget {
    Budget {
        steps: n,
        ..Budget::NONE
    }
}

/// A goal approved at `T0` that ran its one step and is stopped by its steps.
fn stopped_by_steps() -> (Goals, u64) {
    let mut goals = Goals::new();
    let id = goals.set(spec(), T0).unwrap();
    goals.approve(id, T0).unwrap();
    let goal = goals.get_mut(id).unwrap();
    assert_eq!(
        goal.propose(T0, list(), Presence::Here, &RunAll),
        Ok(Verdict::Run)
    );
    let done = StepDone {
        entry: Some(1),
        tokens: 10,
        failed: None,
    };
    goal.finish_step(done).unwrap();
    let verdict = goal.propose(T0 + 1, list(), Presence::Here, &RunAll);
    assert_eq!(verdict, Ok(Verdict::Over(Pause::Budget(Resource::Steps))));
    (goals, id)
}

#[test]
fn more_steps_resume_a_goal_its_steps_stopped() {
    let (mut goals, id) = stopped_by_steps();
    assert_eq!(goals.give(id, T0 + 2, steps(3), None), Ok(State::Active));
    assert_eq!(goals.get(id).unwrap().budget.steps, 4);
}

#[test]
fn a_later_deadline_resumes_a_goal_its_deadline_stopped_and_a_raise_rides_along() {
    let mut goals = Goals::new();
    let id = goals.set(spec(), T0).unwrap();
    goals.approve(id, T0).unwrap();
    let by = T0 + 8 * HOUR;
    let goal = goals.get_mut(id).unwrap();
    let verdict = goal.propose(by, list(), Presence::Here, &RunAll);
    assert_eq!(verdict, Ok(Verdict::Over(Pause::Deadline)));
    // `raise` alone is refused for a deadline stop; `give` takes both.
    assert_eq!(
        goals.give(id, by, steps(5), Some(by + HOUR)),
        Ok(State::Active)
    );
    let goal = goals.get(id).unwrap();
    assert_eq!((goal.budget.steps, goal.by_ms), (6, Some(by + HOUR)));
}

#[test]
fn a_give_is_all_or_nothing() {
    let (mut goals, id) = stopped_by_steps();
    let before = goals.get(id).unwrap().clone();
    // A deadline not later than the old one changes nothing, steps included.
    let old = T0 + 8 * HOUR;
    let got = goals.give(id, T0 + 2, steps(3), Some(old));
    assert!(matches!(got, Err(Refusal::BadSpec(_))), "{got:?}");
    assert_eq!(goals.get(id).unwrap(), &before);
    // Nothing more is no give.
    let got = goals.give(id, T0 + 2, Budget::NONE, None);
    assert!(matches!(got, Err(Refusal::BadSpec(_))), "{got:?}");
    assert_eq!(goals.get(id).unwrap(), &before);
}

#[test]
fn a_give_keeps_a_goal_the_person_paused_paused_and_one_running_running() {
    let mut goals = Goals::new();
    let id = goals.set(spec(), T0).unwrap();
    goals.approve(id, T0).unwrap();
    assert_eq!(goals.give(id, T0, steps(2), None), Ok(State::Active));
    goals.get_mut(id).unwrap().pause().unwrap();
    assert_eq!(
        goals.give(id, T0, steps(2), None),
        Ok(State::Paused(Pause::User))
    );
    assert_eq!(goals.get(id).unwrap().budget.steps, 5);
}

#[test]
fn a_give_is_held_to_the_most_and_a_finished_goal_takes_none() {
    let (mut goals, id) = stopped_by_steps();
    assert_eq!(
        goals.give(id, T0 + 2, steps(u32::MAX), None),
        Ok(State::Active)
    );
    assert_eq!(goals.get(id).unwrap().budget.steps, MAX_STEPS);
    goals.get_mut(id).unwrap().cancel(T0 + 3).unwrap();
    assert_eq!(
        goals.give(id, T0 + 4, steps(1), None),
        Err(Refusal::Finished(State::Cancelled))
    );
}

#[test]
fn a_goal_of_the_most_steps_has_room_in_its_log_for_every_one() {
    const { assert!(MAX_LOG >= MAX_STEPS as usize) };
    assert_eq!(MAX_STEPS, 500);
}

/// The `kai-goals 1` reader takes the one goal the writer can now write: 500
/// steps run and its log full, every field at its longest.
#[test]
fn a_goal_with_its_longest_log_reads_back_from_its_file() {
    let mut goals = Goals::new();
    let mut long = spec();
    long.budget.steps = MAX_STEPS;
    let id = goals.set(long, T0).unwrap();
    goals.approve(id, T0).unwrap();
    let goal = goals.get_mut(id).unwrap();
    for n in 1..=MAX_LOG as u32 {
        let ran = n <= MAX_STEPS;
        goal.log.push(StepLog {
            n,
            at_ms: T0,
            proposal: Proposal {
                row: "r".repeat(ROW_CHARS),
                targets: vec!["p".repeat(255); MAX_TARGETS],
                tier: Tier::Run,
                tokens_est: 100,
            },
            status: if ran {
                StepStatus::Ran
            } else {
                StepStatus::Denied
            },
            entry: ran.then_some(u64::from(n)),
            tokens: 100,
            note: "n".repeat(MAX_TEXT),
        });
    }
    goal.steps_run = MAX_STEPS;
    goal.steps_ok = MAX_STEPS;
    goal.denied = MAX_LOG as u32 - MAX_STEPS;
    goal.asked = goal.denied;
    goal.tokens_spent = 100 * MAX_LOG as u64;
    let text = goals.to_text();
    let back = Goals::parse(&text).expect("the file reads back");
    assert_eq!(back.to_text(), text);
}
