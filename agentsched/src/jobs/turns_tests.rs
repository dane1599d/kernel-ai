//! Agents' jobs among each other (F4's follow-up; ADR 0013 section 2): a higher
//! class first, and its arrival stops a lower class's run; within a class,
//! deficit round robin over the tokens each run took, by weight; aging inside
//! a class only; and a job that gave way to a higher class carries on.

use super::*;
use crate::{AGING_MS, Place};
use std::string::ToString;
use std::vec::Vec;

const GOALS: u64 = 2;
const INDEX: u64 = 3;
const MAINT: u64 = 4;
/// A packaged agent the person is watching: no built-in is interactive yet.
const WATCHED: u64 = 9;

fn by(badge: u64) -> Caller {
    Caller {
        pid: 1_000 + badge,
        badge,
    }
}

fn at(ms: u64) -> Now {
    Now { ms, day: 1 }
}

fn start(jobs: &mut Jobs, badge: u64, now: Now) -> u64 {
    let command = parse("agent-start ask what is due").unwrap().unwrap();
    let reply = jobs.handle(by(badge), command, 40, 20, now);
    reply.strip_prefix("ok ").unwrap().parse().unwrap()
}

fn set(jobs: &mut Jobs, badge: u64, class: Class, weight: u32) {
    jobs.scheduler()
        .set_agent(Agent::builtin(AgentId(badge as u32), class, weight));
}

/// A higher class's job stops the run of a lower one's; the person's
/// requests are no job, and an agent's own class never stops its run. The
/// jobs then run highest class first.
#[test]
fn a_higher_class_stops_a_lower_ones_run_and_runs_first() {
    let mut jobs = Jobs::new(Config::default(), 7);
    set(&mut jobs, WATCHED, Class::Interactive, 1);
    let index = start(&mut jobs, INDEX, at(0));
    assert_eq!(jobs.next_job(at(0)).map(|(t, _)| t), Some(index));
    assert!(!jobs.outranked(index));
    let maint = start(&mut jobs, MAINT, at(10));
    assert!(jobs.outranked(index), "background outranks embedding work");
    let goals = start(&mut jobs, GOALS, at(20));
    assert!(!jobs.outranked(goals), "its own class does not stop it");
    assert!(!jobs.outranked(maint));
    let watched = start(&mut jobs, WATCHED, at(30));
    assert!(jobs.outranked(goals) && jobs.outranked(maint) && jobs.outranked(index));
    assert!(!jobs.outranked(watched));
    jobs.ran(index, 3, at(40), None);
    let mut order = Vec::new();
    while let Some((ticket, _)) = jobs.next_job(at(50)) {
        order.push(ticket);
        jobs.ran(ticket, 10, at(60), Some("ok done".to_string()));
    }
    // Within the background, deficit round robin visits in badge order.
    assert_eq!(order, [watched, goals, maint, index]);
}

/// Runs `badges`' jobs, each always with one waiting, for `ms` of the loop's
/// time: a run of `badge` takes `tokens(badge)` tokens at `ms_per_token`.
/// The tokens each got, and the longest any job waited between its runs.
fn backlog(
    jobs: &mut Jobs,
    badges: &[u64],
    tokens: impl Fn(u64) -> u32,
    ms_per_token: u64,
    ms: u64,
) -> (Vec<u64>, u64) {
    let mut got = std::vec![0u64; badges.len()];
    let mut waiting: Vec<(u64, u64)> = badges.iter().map(|b| (start(jobs, *b, at(0)), 0)).collect();
    let (mut now, mut longest) = (0, 0);
    while now < ms {
        let (ticket, job) = jobs
            .next_job(at(now))
            .expect("every agent has a job waiting");
        let badge = job.badge;
        let i = badges
            .iter()
            .position(|b| *b == badge)
            .expect("one of the backlog's");
        assert_eq!(waiting[i].0, ticket, "its one job");
        longest = longest.max(now - waiting[i].1);
        let took = tokens(badge);
        now += u64::from(took) * ms_per_token;
        jobs.ran(ticket, took, at(now), Some("ok done".to_string()));
        got[i] += u64::from(took);
        let taken = jobs.handle(by(badge), Command::Take(ticket), 0, 0, at(now));
        assert!(taken.ends_with("ok done"), "{taken}");
        waiting[i] = (start(jobs, badge, at(now)), now);
    }
    (got, longest)
}

/// Deficit round robin over the tokens each run took: a chatty agent, whose
/// jobs take ten times the tokens, gets no more of the model than a quiet one
/// over many rounds, and weights share it out (within 20%, the crate's bound).
#[test]
fn a_chatty_agent_cannot_crowd_out_a_quiet_one() {
    let chatty = |badge| if badge == GOALS { 300 } else { 30 };
    let mut jobs = Jobs::new(Config::default(), 7);
    let (got, _) = backlog(&mut jobs, &[GOALS, MAINT], chatty, 1, 600_000);
    let share = got[0] as f64 / (got[0] + got[1]) as f64;
    assert!(
        (0.4..=0.6).contains(&share),
        "goals got {share:.2} of {got:?}"
    );
    // maint's weight of 3 is three quarters of the class's.
    let mut jobs = Jobs::new(Config::default(), 7);
    set(&mut jobs, MAINT, Class::Background, 3);
    let (got, _) = backlog(&mut jobs, &[GOALS, MAINT], chatty, 1, 600_000);
    let share = got[1] as f64 / (got[0] + got[1]) as f64;
    assert!(
        (0.6..=0.9).contains(&share),
        "maint got {share:.2} of {got:?}"
    );
}

/// Aging, inside a class only: maint, of weight 1 beside goals of 100, waits
/// past a minute for its turn and then goes to the front of its class; the
/// embedding job, waiting all the while, never goes above the background.
#[test]
fn a_job_waiting_a_minute_goes_to_the_front_of_its_class_only() {
    let mut jobs = Jobs::new(Config::default(), 7);
    set(&mut jobs, GOALS, Class::Background, 100);
    let index = start(&mut jobs, INDEX, at(0));
    // goals' jobs take 3 s; maint's 15 s, a debt a visit of 32 tokens pays slowly.
    let tokens = |badge| if badge == GOALS { 100 } else { 500 };
    let (got, longest) = backlog(&mut jobs, &[GOALS, MAINT], tokens, 30, 600_000);
    assert!(got[0] > got[1], "goals' weight still counts: {got:?}");
    assert!(got[1] >= 5 * 500, "maint ran each time it aged: {got:?}");
    assert!(
        longest <= AGING_MS + 15_000,
        "a job waited {longest} ms, past the minute and a run"
    );
    assert!(jobs.waits(index), "the embedding job never ran");
}

/// A job that gave way to a higher class's is kept as it was, runs once the
/// higher class is done, and carries on: its runs' time and tokens are one
/// job's, told with its answer.
#[test]
fn a_job_that_gave_way_to_a_higher_class_carries_on() {
    let mut jobs = Jobs::new(Config::default(), 7);
    let index = start(&mut jobs, INDEX, at(0));
    assert_eq!(jobs.next_job(at(0)).map(|(t, _)| t), Some(index));
    let goals = start(&mut jobs, GOALS, at(1_000));
    assert!(jobs.outranked(index));
    // It gave way at its next step's end, partway, and was kept in the pool.
    jobs.ran(index, 12, at(1_100), None);
    jobs.gave_way(index, 1_100);
    jobs.kept(index, Place::Ram, 1 << 20, 1_100);
    assert_eq!(jobs.next_job(at(1_100)).map(|(t, _)| t), Some(goals));
    jobs.ran(goals, 20, at(3_000), Some("ok goals' answer".to_string()));
    assert!(jobs.let_go(3_000).is_empty(), "its state is still kept");
    assert_eq!(jobs.next_job(at(3_000)).map(|(t, _)| t), Some(index));
    assert_eq!(jobs.unkeep(index), Some(Place::Ram));
    assert!(!jobs.expired(index, 3_000));
    jobs.ran(index, 8, at(3_900), Some("ok index's answer".to_string()));
    assert_eq!(jobs.job(index).unwrap().ran_ms, 1_100 + 900);
    let taken = jobs.handle(by(INDEX), Command::Take(index), 0, 0, at(4_000));
    assert_eq!(taken, "used 20 ok index's answer");
}
