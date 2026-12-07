//! A step the shell was too busy to take (`Outcome::Busy`, #1362's review): it
//! never reached the door, so it is sent again after a wait that grows, never
//! past the goal's deadline or wall time, and a cancel meanwhile logs it as
//! held, not as run and failed.

use super::*;

/// Steps the shell is too busy to take for the first `busy` sends; then they
/// run. Each send is recorded with its time.
struct Busy {
    sends: usize,
    busy: usize,
}

impl Steps<&'static str> for Busy {
    fn run(&mut self, _goal: u64, _step: &Step<&'static str>) -> Outcome {
        self.sends += 1;
        if self.sends <= self.busy {
            return Outcome::Busy;
        }
        Outcome::Done(StepDone {
            entry: Some(300),
            tokens: 0,
            failed: None,
        })
    }
}

fn turn(
    runner: &mut Runner<&'static str>,
    goals: &mut Goals,
    now: u64,
    busy: &mut Busy,
) -> Vec<Event> {
    let mut planner = Script(VecDeque::from([Plan::Step(step("fs_list"))]));
    let mut parts = Parts {
        planner: &mut planner,
        door: &AsksForTrash,
        steps: busy,
    };
    runner.turn(goals, now, Presence::Here, &mut parts)
}

#[test]
fn a_busy_step_is_sent_again_after_a_wait_that_doubles() {
    let mut goals = Goals::new();
    let id = approved(&mut goals);
    let mut busy = Busy { sends: 0, busy: 2 };
    let mut runner = Runner::new();
    turn(&mut runner, &mut goals, T0 + 1, &mut busy);
    assert_eq!(busy.sends, 1);
    assert_eq!(goals.get(id).unwrap().flight, Some(1));
    // Not sent again each turn: first after BUSY_FIRST_MS.
    for now in [T0 + 2, T0 + 1_000, T0 + BUSY_FIRST_MS] {
        turn(&mut runner, &mut goals, now, &mut busy);
    }
    assert_eq!(busy.sends, 1, "held for the first wait");
    turn(&mut runner, &mut goals, T0 + 1 + BUSY_FIRST_MS, &mut busy);
    assert_eq!(busy.sends, 2);
    // Busy again: the next wait is twice as long.
    let second = T0 + 1 + BUSY_FIRST_MS;
    turn(&mut runner, &mut goals, second + BUSY_FIRST_MS, &mut busy);
    assert_eq!(busy.sends, 2, "the wait doubled");
    let ran = turn(
        &mut runner,
        &mut goals,
        second + 2 * BUSY_FIRST_MS,
        &mut busy,
    );
    assert_eq!(busy.sends, 3);
    assert!(
        matches!(
            &ran[..],
            [Event::Ran {
                step: 1,
                entry: Some(300),
                ..
            }]
        ),
        "{ran:?}"
    );
    let goal = goals.get(id).unwrap();
    assert_eq!((goal.steps_run, goal.failed), (1, 0));
}

#[test]
fn a_busy_step_is_never_sent_past_the_deadline() {
    let mut goals = Goals::new();
    let id = approved(&mut goals);
    let mut busy = Busy { sends: 0, busy: 1 };
    let mut runner = Runner::new();
    turn(&mut runner, &mut goals, T0 + 1, &mut busy);
    let late = turn(&mut runner, &mut goals, T0 + 8 * HOUR + 1, &mut busy);
    assert_eq!(busy.sends, 1, "not sent past the deadline");
    assert!(
        late.iter().any(|e| matches!(
            e,
            Event::Paused {
                pause: Pause::Deadline,
                ..
            }
        )),
        "{late:?}"
    );
    let goal = goals.get(id).unwrap();
    assert_eq!(goal.state, State::Paused(Pause::Deadline));
    assert_eq!(goal.flight, None);
    assert_eq!((goal.steps_run, goal.failed), (0, 0));
    let last = goal.log.last().unwrap();
    assert_eq!(last.status, StepStatus::Held);
    assert_eq!(last.note, "the deadline passed");
}

#[test]
fn a_cancel_while_a_step_is_unsent_logs_it_held_not_failed() {
    let mut goals = Goals::new();
    let id = approved(&mut goals);
    let mut busy = Busy { sends: 0, busy: 1 };
    let mut runner = Runner::new();
    turn(&mut runner, &mut goals, T0 + 1, &mut busy);
    let goal = goals.get_mut(id).unwrap();
    assert!(runner.withdraw_unsent(goal));
    goal.cancel(T0 + 2).unwrap();
    assert_eq!((goal.steps_run, goal.failed), (0, 0));
    let last = goal.log.last().unwrap();
    assert_eq!(last.status, StepStatus::Held);
    assert_eq!(last.note, UNSENT_ENDED);
    // What the goal keeps reads back.
    let text = goals.to_text();
    assert!(Goals::parse(&text).is_ok(), "{text}");
    turn(&mut runner, &mut goals, T0 + 1 + BUSY_FIRST_MS, &mut busy);
    assert_eq!(busy.sends, 1, "a cancelled goal's step is not sent");
}

/// Steps that answer with `replies` in order, then run; each send counted.
struct Replies {
    sends: usize,
    replies: VecDeque<Outcome>,
}

impl Steps<&'static str> for Replies {
    fn run(&mut self, _goal: u64, _step: &Step<&'static str>) -> Outcome {
        self.sends += 1;
        self.replies.pop_front().unwrap_or(Outcome::Done(StepDone {
            entry: Some(300),
            tokens: 0,
            failed: None,
        }))
    }
}

fn replies(outcomes: &[Outcome]) -> Replies {
    Replies {
        sends: 0,
        replies: outcomes.iter().cloned().collect(),
    }
}

fn turn_replies(
    runner: &mut Runner<&'static str>,
    goals: &mut Goals,
    now: u64,
    steps: &mut Replies,
) -> Vec<Event> {
    let mut planner = Script(VecDeque::from([Plan::Step(step("fs_list"))]));
    let mut parts = Parts {
        planner: &mut planner,
        door: &AsksForTrash,
        steps,
    };
    runner.turn(goals, now, Presence::Here, &mut parts)
}

/// A goal approved at `T0` with a wall budget of `wall_ms`.
fn timed(goals: &mut Goals, wall_ms: u64) -> u64 {
    let mut spec = spec();
    spec.budget.wall_ms = wall_ms;
    let id = goals.set(spec, T0).unwrap();
    goals.approve(id, T0).unwrap();
    id
}

/// The goal is paused for `pause` in `events`, its step held with `note`,
/// counted as neither run nor failed.
fn held(goals: &Goals, id: u64, events: &[Event], pause: Pause, note: &str) {
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Paused { pause: p, .. } if *p == pause)),
        "{events:?}"
    );
    let goal = goals.get(id).unwrap();
    assert_eq!(goal.state, State::Paused(pause));
    assert_eq!(goal.flight, None);
    assert_eq!((goal.steps_run, goal.failed), (0, 0));
    let last = goal.log.last().unwrap();
    assert_eq!((last.status, last.note.as_str()), (StepStatus::Held, note));
}

/// A deadline that passes while a busy step waits pauses the goal then, not
/// once the wait is over (r333's LOW 1).
#[test]
fn a_deadline_that_passes_during_the_wait_pauses_the_goal_then() {
    let mut goals = Goals::new();
    let id = approved(&mut goals);
    let mut steps = replies(&[Outcome::Busy]);
    let mut runner = Runner::new();
    // Sent a second before the deadline, at T0 + 8 hours: busy.
    let sent = T0 + 8 * HOUR - 1_000;
    turn_replies(&mut runner, &mut goals, sent, &mut steps);
    // Past the deadline, still inside the first wait.
    let late = turn_replies(&mut runner, &mut goals, sent + 1_001, &mut steps);
    assert_eq!(steps.sends, 1);
    held(&goals, id, &late, Pause::Deadline, "the deadline passed");
}

/// The wall budget running out during the wait holds the step the same way.
#[test]
fn a_wall_budget_used_up_during_the_wait_holds_the_step() {
    let mut goals = Goals::new();
    let id = timed(&mut goals, 1_000);
    let mut steps = replies(&[Outcome::Busy]);
    let mut runner = Runner::new();
    turn_replies(&mut runner, &mut goals, T0 + 1, &mut steps);
    let late = turn_replies(&mut runner, &mut goals, T0 + 1_500, &mut steps);
    assert_eq!(steps.sends, 1);
    let wall = Pause::Budget(Resource::Wall);
    held(&goals, id, &late, wall, "the time budget is used up");
}

/// However many busy answers come, the wait stops growing at BUSY_MAX_MS.
#[test]
fn the_wait_stays_at_the_longest_after_many_busy_answers() {
    let mut goals = Goals::new();
    approved(&mut goals);
    let mut steps = replies(&vec![Outcome::Busy; 8]);
    let mut runner = Runner::new();
    let mut sent_at = Vec::new();
    for now in (T0 + 1..T0 + 400_000).step_by(1_000) {
        let before = steps.sends;
        turn_replies(&mut runner, &mut goals, now, &mut steps);
        if steps.sends > before {
            sent_at.push(now);
        }
    }
    let waits: Vec<u64> = sent_at.windows(2).map(|w| w[1] - w[0]).collect();
    let max = BUSY_MAX_MS;
    let first = BUSY_FIRST_MS;
    // The ninth send ran the step; the next goal steps then run each turn.
    assert_eq!(
        waits[..8],
        [
            first,
            2 * first,
            4 * first,
            8 * first,
            16 * first,
            max,
            max,
            max
        ]
    );
}

/// A busy step later put on the card (`Later`) has reached the door: it is no
/// longer unsent, so a cancel ends it in flight as any carded step.
#[test]
fn a_busy_step_that_reaches_the_card_is_no_longer_unsent() {
    let mut goals = Goals::new();
    let id = approved(&mut goals);
    let mut steps = replies(&[Outcome::Busy, Outcome::Later]);
    let mut runner = Runner::new();
    turn_replies(&mut runner, &mut goals, T0 + 1, &mut steps);
    turn_replies(&mut runner, &mut goals, T0 + 1 + BUSY_FIRST_MS, &mut steps);
    assert_eq!(steps.sends, 2);
    let goal = goals.get_mut(id).unwrap();
    assert!(!runner.withdraw_unsent(goal));
    goal.cancel(T0 + 1 + BUSY_FIRST_MS).unwrap();
    let last = goal.log.last().unwrap();
    assert_eq!(
        (last.status, last.note.as_str()),
        (StepStatus::Failed, crate::ENDED_IN_FLIGHT)
    );
}

/// The ceiling refusing a busy step as it is sent again (a cancel's yes revoked
/// it before the agent read the cancel) holds it, never sent; a step refused on
/// its first send still fails (r333's LOW 2).
#[test]
fn a_busy_step_refused_when_sent_again_is_held_not_failed() {
    let mut goals = Goals::new();
    let id = approved(&mut goals);
    let revoked = || Outcome::Refused("the goal was revoked".to_string());
    let mut steps = replies(&[Outcome::Busy, revoked()]);
    let mut runner = Runner::new();
    turn_replies(&mut runner, &mut goals, T0 + 1, &mut steps);
    turn_replies(&mut runner, &mut goals, T0 + 1 + BUSY_FIRST_MS, &mut steps);
    let goal = goals.get(id).unwrap();
    assert_eq!(goal.flight, None);
    assert_eq!((goal.steps_run, goal.failed), (0, 0));
    let last = goal.log.last().unwrap();
    assert_eq!(last.status, StepStatus::Held);
    assert!(last.note.starts_with(UNSENT_REFUSED), "{}", last.note);
    let mut goals = Goals::new();
    let id = approved(&mut goals);
    let mut steps = replies(&[revoked()]);
    turn_replies(&mut Runner::new(), &mut goals, T0 + 1, &mut steps);
    let goal = goals.get(id).unwrap();
    assert_eq!((goal.steps_run, goal.failed), (1, 1));
}
