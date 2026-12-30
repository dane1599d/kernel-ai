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
    const { assert!(MAX_LOG >= MAX_STEPS as usize + 64) };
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

#[test]
fn a_give_that_leaves_the_goal_paused_needs_no_room_and_one_that_wakes_it_does() {
    // Goal `stopped` is held by its steps, `paused` is the person's.
    let (mut goals, stopped) = stopped_by_steps();
    let paused = goals.set(spec(), T0).unwrap();
    goals.approve(paused, T0).unwrap();
    goals.get_mut(paused).unwrap().pause().unwrap();
    // MAX_ACTIVE others are live: no room for one more.
    for _ in 0..MAX_ACTIVE {
        let id = goals.set(spec(), T0).unwrap();
        goals.approve(id, T0).unwrap();
    }
    assert_eq!(
        goals.give(paused, T0, steps(1), None),
        Ok(State::Paused(Pause::User))
    );
    let before = goals.get(stopped).unwrap().clone();
    assert_eq!(
        goals.give(stopped, T0, steps(1), None),
        Err(Refusal::TooManyActive)
    );
    assert_eq!(goals.get(stopped).unwrap(), &before);
}

#[test]
fn more_time_for_a_goal_past_its_time_counts_from_now() {
    let mut goals = Goals::new();
    let mut short = spec();
    short.budget.wall_ms = HOUR;
    short.by_ms = None;
    let id = goals.set(short, T0).unwrap();
    goals.approve(id, T0).unwrap();
    let late = T0 + 3 * HOUR;
    let verdict = goals
        .get_mut(id)
        .unwrap()
        .propose(late, list(), Presence::Here, &RunAll);
    assert_eq!(verdict, Ok(Verdict::Over(Pause::Budget(Resource::Wall))));
    let hour = Budget {
        wall_ms: HOUR,
        ..Budget::NONE
    };
    assert_eq!(goals.give(id, late, hour, None), Ok(State::Active));
    assert_eq!(goals.get(id).unwrap().budget.wall_ms, 4 * HOUR);
}

#[test]
fn the_persons_pause_takes_a_stopped_goal_as_theirs() {
    let (mut goals, id) = stopped_by_steps();
    goals.get_mut(id).unwrap().pause().unwrap();
    assert_eq!(goals.get(id).unwrap().state, State::Paused(Pause::User));
    // Its resume goes on, and the step it lacks stops it again.
    goals.resume(id).unwrap();
    let verdict = goals
        .get_mut(id)
        .unwrap()
        .propose(T0 + 3, list(), Presence::Here, &RunAll);
    assert_eq!(verdict, Ok(Verdict::Over(Pause::Budget(Resource::Steps))));
}

#[test]
fn a_finished_goal_sheds_its_log_but_a_step_cut_off_by_its_end_keeps_its_line() {
    let (mut goals, id) = stopped_by_steps();
    goals.get_mut(id).unwrap().cancel(T0 + 3).unwrap();
    goals.shed_finished();
    assert!(goals.get(id).unwrap().log.is_empty());
    assert_eq!(goals.get(id).unwrap().steps_run, 1);
    // A step in flight at the end keeps its one line, to finish into.
    let mut goals = Goals::new();
    let id = goals.set(spec(), T0).unwrap();
    goals.approve(id, T0).unwrap();
    goals
        .get_mut(id)
        .unwrap()
        .propose(T0, list(), Presence::Here, &RunAll)
        .unwrap();
    goals.get_mut(id).unwrap().cancel(T0 + 1).unwrap();
    goals.shed_finished();
    assert_eq!(goals.get(id).unwrap().log.len(), 1);
    let done = StepDone {
        entry: Some(9),
        tokens: 1,
        failed: None,
    };
    assert_eq!(goals.get_mut(id).unwrap().finish_step(done), Ok(()));
}

#[test]
fn a_goals_tokens_are_held_to_goal_sets_most() {
    let (mut goals, id) = stopped_by_steps();
    let lots = Budget {
        tokens: u64::MAX,
        ..Budget::NONE
    };
    goals.give(id, T0 + 2, lots, None).unwrap();
    assert_eq!(goals.get(id).unwrap().budget.tokens, 200_000);
}
