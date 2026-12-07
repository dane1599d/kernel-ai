//! Agents' jobs among each other (F4's follow-up; ADR 0013 section 2): a higher
//! class first, and its arrival stops a lower class's run; within a class,
//! deficit round robin over the tokens each run took, by weight; aging inside
//! a class only; and a job that gave way to a higher class carries on.

use super::*;
use crate::{AGING_MS, BLOCK_TOKENS, Place};
use kept::KEEP_MS;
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

fn deficit(jobs: &Jobs, badge: u64) -> i64 {
    jobs.sched.agents[&AgentId(badge as u32)].deficit
}

/// r210: an answer that gave way and is held only in its slot runs next in
/// its class, ahead of a peer whose job would overwrite the slot, though its
/// partial run put its agent in debt. Kept elsewhere (or past its time), it
/// waits its turn as any job does.
#[test]
fn an_answer_held_only_in_its_slot_runs_next_in_its_class() {
    let mut jobs = Jobs::new(Config::default(), 7);
    let goals = start(&mut jobs, GOALS, at(0));
    let maint = start(&mut jobs, MAINT, at(0));
    assert_eq!(jobs.next_job(at(0)).map(|(t, _)| t), Some(goals));
    // The person's request stopped it after 100 tokens; llm kept it nowhere.
    jobs.ran(goals, 100, at(5_000), None);
    jobs.gave_way(goals, 5_000);
    assert!(deficit(&jobs, GOALS) < 0, "its partial run is paid for");
    assert!(jobs.slot_only(goals, 5_000));
    assert_eq!(jobs.next_job(at(6_000)).map(|(t, _)| t), Some(goals));
    jobs.ran(goals, 50, at(8_000), Some("ok done".to_string()));
    // Still charged: maint goes next.
    assert_eq!(jobs.next_job(at(8_000)).map(|(t, _)| t), Some(maint));

    // Kept in the pool, it no longer needs its slot: maint's turn comes first.
    let mut jobs = Jobs::new(Config::default(), 7);
    let again = start(&mut jobs, GOALS, at(0));
    let maint = start(&mut jobs, MAINT, at(0));
    assert_eq!(jobs.next_job(at(0)).map(|(t, _)| t), Some(again));
    jobs.ran(again, 100, at(10_000), None);
    jobs.gave_way(again, 10_000);
    jobs.kept(again, Place::Ram, 1 << 20, 10_000);
    assert!(!jobs.slot_only(again, 10_000));
    assert_eq!(jobs.next_job(at(10_000)).map(|(t, _)| t), Some(maint));
    // And one past its time starts again from its prompt anyway.
    assert!(!jobs.slot_only(again, 10_000 + KEEP_MS));
}

/// An agent picked alone in its class pays nothing for that run, even if a
/// peer came while it ran: it took no one's turn.
#[test]
fn a_run_picked_alone_leaves_no_debt_for_a_peer_that_came_meanwhile() {
    let mut jobs = Jobs::new(Config::default(), 7);
    let goals = start(&mut jobs, GOALS, at(0));
    assert_eq!(jobs.next_job(at(0)).map(|(t, _)| t), Some(goals));
    let maint = start(&mut jobs, MAINT, at(1_000));
    jobs.ran(goals, 300, at(2_000), Some("ok done".to_string()));
    assert!(deficit(&jobs, GOALS) >= 0);
    // Picked with a peer waiting, it pays.
    let goals = start(&mut jobs, GOALS, at(2_000));
    let first = jobs.next_job(at(2_000)).map(|(t, _)| t).unwrap();
    jobs.ran(first, 300, at(3_000), Some("ok done".to_string()));
    let payer = if first == goals { GOALS } else { MAINT };
    assert!(first == goals || first == maint);
    assert!(deficit(&jobs, payer) < 0);
}

/// A job stopped while its agent is in debt leaves the debt with the agent:
/// its next job waits for the peer it owes.
#[test]
fn a_job_dropped_in_debt_leaves_the_debt() {
    let mut jobs = Jobs::new(Config::default(), 7);
    let goals = start(&mut jobs, GOALS, at(0));
    let maint = start(&mut jobs, MAINT, at(0));
    assert_eq!(jobs.next_job(at(0)).map(|(t, _)| t), Some(goals));
    jobs.ran(goals, 300, at(1_000), None);
    jobs.handle(by(GOALS), Command::Stop(goals), 0, 0, at(1_000));
    assert!(deficit(&jobs, GOALS) < 0);
    let goals = start(&mut jobs, GOALS, at(1_000));
    assert_eq!(jobs.next_job(at(1_000)).map(|(t, _)| t), Some(maint));
    jobs.ran(maint, 30, at(2_000), Some("ok done".to_string()));
    assert!(jobs.waits(goals));
}

/// An agent that leaves its class with credit keeps at most one visit's
/// worth for when it comes back, at its weight then.
#[test]
fn credit_kept_over_a_leave_is_at_most_one_visit() {
    let mut jobs = Jobs::new(Config::default(), 7);
    set(&mut jobs, GOALS, Class::Background, 10);
    let goals = start(&mut jobs, GOALS, at(0));
    start(&mut jobs, MAINT, at(0));
    assert_eq!(jobs.next_job(at(0)).map(|(t, _)| t), Some(goals));
    jobs.ran(goals, 1, at(10), None);
    assert_eq!(deficit(&jobs, GOALS), 10 * 32 - 1);
    set(&mut jobs, GOALS, Class::Background, 1);
    jobs.handle(by(GOALS), Command::Stop(goals), 0, 0, at(20));
    assert_eq!(deficit(&jobs, GOALS), 32);
}

/// Runs charged no tokens (a server's answer counts none) never end their
/// agent's visit, so its peer waits for aging: at most a minute and a run.
#[test]
fn runs_of_no_tokens_hold_a_peer_back_no_longer_than_aging() {
    let mut jobs = Jobs::new(Config::default(), 7);
    let mut waiting = [
        (start(&mut jobs, GOALS, at(0)), 0u64),
        (start(&mut jobs, MAINT, at(0)), 0),
    ];
    let (mut now, mut longest, mut maints) = (0, 0, 0);
    while now < 600_000 {
        let (ticket, job) = jobs.next_job(at(now)).unwrap();
        let i = usize::from(job.badge == MAINT);
        let badge = job.badge;
        assert_eq!(waiting[i].0, ticket);
        longest = longest.max(now - waiting[i].1);
        now += 1_000;
        let tokens = if badge == GOALS { 0 } else { 30 };
        jobs.ran(ticket, tokens, at(now), Some("ok done".to_string()));
        jobs.handle(by(badge), Command::Take(ticket), 0, 0, at(now));
        waiting[i] = (start(&mut jobs, badge, at(now)), now);
        maints += i;
    }
    assert!(maints >= 9, "maint ran {maints} times");
    assert!(longest <= AGING_MS + 2_000, "a job waited {longest} ms");
}

/// rc34: of two answers that gave way, held in no place but the slot, the
/// slot holds the later one, and that one goes first: index gave way to
/// goals, goals to the person, and maint, waiting, must not take the slot.
#[test]
fn of_two_slot_only_answers_the_later_give_way_goes_first() {
    let mut jobs = Jobs::new(Config::default(), 7);
    let index = start(&mut jobs, INDEX, at(0));
    assert_eq!(jobs.next_job(at(0)).map(|(t, _)| t), Some(index));
    let goals = start(&mut jobs, GOALS, at(500));
    jobs.ran(index, 10, at(1_000), None);
    jobs.gave_way(index, 1_000);
    let maint = start(&mut jobs, MAINT, at(1_000));
    assert_eq!(jobs.next_job(at(1_000)).map(|(t, _)| t), Some(goals));
    jobs.ran(goals, 100, at(2_000), None);
    jobs.gave_way(goals, 2_000);
    assert!(jobs.slot_only(index, 2_000) && jobs.slot_only(goals, 2_000));
    assert_eq!(jobs.next_job(at(2_000)).map(|(t, _)| t), Some(goals));
    assert!(jobs.waits(maint));
}

/// S13-1's typed run (run 46796693673, the 12-02 follow-up), as llm ran it:
/// goals' ask is picked alone, before maint's comes, so that first run owes
/// nothing; then the person's requests stop goals' job after windows of 21,
/// 17, 4 and 29 tokens (a carried-on answer computes no prompt again). llm
/// keeps each answer that gave way in the pool, brings it back as it runs
/// again (`unkeep`), and lets go what no job holds. A visit is
/// [`BLOCK_TOKENS`] at weight 1, so goals keeps its turn for the four
/// windows S13-1 typed (32 - 17 - 4 > 0), and maint's comes in the fifth:
/// a bounded wait, not starvation.
#[test]
fn under_steady_typing_the_peer_runs_once_a_visit_is_spent() {
    let mut jobs = Jobs::new(Config::default(), 7);
    let goals = start(&mut jobs, GOALS, at(0));
    assert_eq!(jobs.next_job(at(0)).map(|(t, _)| t), Some(goals));
    let maint = start(&mut jobs, MAINT, at(5));
    let mut now = 3_400;
    // Its first run: the prompt's 40 and 21 tokens, picked alone.
    jobs.gave_way(goals, now);
    jobs.kept(goals, Place::Ram, 10 << 20, now);
    jobs.ran(goals, 40 + 21, at(now), None);
    jobs.let_go(now);
    assert_eq!(
        deficit(&jobs, GOALS),
        BLOCK_TOKENS as i64,
        "alone, it owes nothing"
    );
    let mut ran = std::vec![goals];
    for tokens in [17u32, 4, 29, 20] {
        // The person's request, then the window.
        now += 1_800;
        let (ticket, _) = jobs.next_job(at(now)).expect("both wait");
        ran.push(ticket);
        jobs.unkeep(ticket);
        now += 3_500;
        jobs.gave_way(ticket, now);
        jobs.kept(ticket, Place::Ram, 10 << 20, now);
        jobs.ran(ticket, tokens, at(now), None);
        jobs.let_go(now);
    }
    assert_eq!(ran, [goals, goals, goals, goals, maint]);
}
