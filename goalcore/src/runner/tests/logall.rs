//! All goals' logs together hold at most `MAX_LOG_ALL` lines: at it no goal is
//! planned, so the goals agent's heap stays bounded; a finished goal's shed log
//! makes room again.

use super::*;

/// `n` plain lines in goal `id`'s log.
fn fill(goals: &mut Goals, id: u64, n: usize) {
    let goal = goals.get_mut(id).unwrap();
    let line = crate::StepLog {
        n: 0,
        at_ms: T0,
        proposal: crate::Proposal {
            tier: Tier::Run,
            row: "fs_list".to_string(),
            targets: vec!["reports".to_string()],
            tokens_est: 0,
        },
        status: StepStatus::Denied,
        entry: None,
        tokens: 0,
        note: String::new(),
    };
    for at in 0..n {
        goal.log.push(crate::StepLog {
            n: at as u32 + 1,
            ..line.clone()
        });
    }
}

#[test]
fn at_the_lines_all_goals_hold_no_goal_is_planned_until_one_finishes() {
    let mut goals = Goals::new();
    let full = approved(&mut goals);
    let next = approved(&mut goals);
    fill(&mut goals, full, crate::MAX_LOG_ALL);
    assert_eq!(goals.logged(), crate::MAX_LOG_ALL);
    let (mut runner, mut steps) = (Runner::new(), Recorded::default());
    let mut planner = Script(VecDeque::from([Plan::Step(step("fs_list"))]));
    let events = turn_with(&mut runner, &mut goals, T0 + 1, &mut planner, &mut steps);
    assert!(events.is_empty(), "{events:?}");
    assert!(steps.ran.is_empty());
    assert_eq!(goals.get(next).unwrap().state, State::Active);
    // The full goal finishes, and its shed log makes room.
    goals.get_mut(full).unwrap().cancel(T0 + 2).unwrap();
    goals.shed_finished();
    assert_eq!(goals.logged(), 0);
    let events = turn_with(&mut runner, &mut goals, T0 + 3, &mut planner, &mut steps);
    assert!(!steps.ran.is_empty(), "{events:?}");
}
