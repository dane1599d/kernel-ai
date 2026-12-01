//! F4: where a job's state goes as it leaves its slot, and when it is let go.

use super::super::{Caller, Command, parse};
use super::*;
use crate::{Agent, Budgets, Config, Now};
use std::string::String;

const GOALS: u64 = 2;
const INDEX: u64 = 3;
const MIB: u64 = 1 << 20;
const NOW: Now = Now { ms: 0, day: 1 };

fn jobs(pool_mib: u64) -> Jobs {
    let mut jobs = Jobs::new(Config::default(), 7);
    jobs.set_pool_bytes(pool_mib * MIB);
    jobs
}

/// A job of `badge`'s, waiting.
fn start(jobs: &mut Jobs, badge: u64) -> u64 {
    let caller = Caller {
        pid: 1_000 + badge,
        badge,
    };
    let command = parse("agent-start ask what is due").unwrap().unwrap();
    let reply: String = jobs.handle(caller, command, 40, 20, NOW);
    reply.strip_prefix("ok ").unwrap().parse().unwrap()
}

fn stop(jobs: &mut Jobs, badge: u64, ticket: u64) {
    let caller = Caller {
        pid: 1_000 + badge,
        badge,
    };
    jobs.handle(caller, Command::Stop(ticket), 0, 0, NOW);
}

/// Parks `ticket`'s state of `mib`, making room first, as llm does: the places
/// it went, demoted snapshots first.
fn park(jobs: &mut Jobs, ticket: u64, mib: u64, now_ms: u64) -> Vec<(u64, Place)> {
    let mut moves = Vec::new();
    loop {
        match jobs.park(ticket, mib * MIB, now_ms) {
            Park::Demote { ticket: other, to } => {
                let bytes = jobs.kept.get(&other).map_or(0, |k| k.bytes);
                jobs.kept(other, to, bytes, now_ms);
                moves.push((other, to));
            }
            Park::To(to) => {
                jobs.kept(ticket, to, mib * MIB, now_ms);
                moves.push((ticket, to));
                return moves;
            }
        }
    }
}

/// The ladder: the pool while it has room, then a spill file, then nowhere.
#[test]
fn a_state_goes_to_the_pool_then_spills_then_is_dropped() {
    let mut jobs = jobs(100);
    let a = start(&mut jobs, GOALS);
    let b = start(&mut jobs, GOALS);
    assert_eq!(park(&mut jobs, a, 60, 0), [(a, Place::Ram)]);
    assert_eq!(jobs.ram_bytes(None), 60 * MIB);
    // A full pool demotes the older snapshot of the same class to a spill file.
    assert_eq!(
        park(&mut jobs, b, 60, 1),
        [(a, Place::Spill), (b, Place::Ram)]
    );
    assert_eq!(jobs.kept_at(a), Some(Place::Spill));
    // No pool at all: every state spills; no spill either: it is dropped.
    let mut none = self::jobs(0);
    let c = start(&mut none, GOALS);
    assert_eq!(none.park(c, MIB, none.now_ms), Park::To(Place::Spill));
    none.set_spill(false);
    assert_eq!(none.park(c, MIB, none.now_ms), Park::To(Place::Cold));
    // Nothing computed is nothing to keep.
    assert_eq!(none.park(c, 0, none.now_ms), Park::To(Place::Cold));
}

/// An idle holder's snapshot is demoted first, then the lowest class; a
/// snapshot of a higher class never gives way to a lower one.
#[test]
fn idle_holders_then_the_lowest_class_give_way() {
    let mut jobs = jobs(100);
    let old = start(&mut jobs, GOALS);
    let index = start(&mut jobs, INDEX);
    let new = start(&mut jobs, GOALS);
    park(&mut jobs, old, 40, 0);
    park(&mut jobs, index, 40, IDLE_HOLD_MS - 1_000);
    jobs.now_ms = IDLE_HOLD_MS + 1_000;
    // `old` has waited past IDLE_HOLD_MS: it goes before the index class's.
    assert_eq!(
        park(&mut jobs, new, 40, IDLE_HOLD_MS + 1_000),
        [(old, Place::Spill), (new, Place::Ram)]
    );
    // Neither is idle now: the lowest class goes.
    let more = start(&mut jobs, GOALS);
    jobs.now_ms = IDLE_HOLD_MS + 2_000;
    assert_eq!(
        park(&mut jobs, more, 40, IDLE_HOLD_MS + 2_000),
        [(index, Place::Spill), (more, Place::Ram)]
    );
    // The index class's state finds no lower snapshot to push out.
    let low = start(&mut jobs, INDEX);
    assert_eq!(
        jobs.park(low, 40 * MIB, jobs.now_ms),
        Park::To(Place::Spill)
    );
}

/// An agent over its pool share spills its own state, even with room in the
/// pool.
#[test]
fn an_agent_over_its_share_spills_its_own() {
    let mut jobs = jobs(512);
    jobs.scheduler().set_agent(Agent {
        id: crate::AgentId(GOALS as u32),
        class: crate::Class::Background,
        weight: 1,
        budgets: Some(Budgets {
            tokens_per_day: 100_000,
            kv_positions: 2_048,
            pool_mib: 64,
        }),
    });
    let a = start(&mut jobs, GOALS);
    let b = start(&mut jobs, GOALS);
    assert_eq!(park(&mut jobs, a, 50, 0), [(a, Place::Ram)]);
    assert_eq!(jobs.park(b, 20 * MIB, jobs.now_ms), Park::To(Place::Spill));
    assert_eq!(jobs.park(b, 14 * MIB, jobs.now_ms), Park::To(Place::Ram));
}

/// Forgetting really forgets: a state goes when its job ends however it ends,
/// and none is kept KEEP_MS or more, counted from its first keeping through
/// restores; a job that starts again from its prompt starts the count again.
#[test]
fn a_state_is_let_go_when_its_job_ends_or_after_ten_minutes() {
    let mut jobs = jobs(512);
    let done = start(&mut jobs, GOALS);
    let stopped = start(&mut jobs, GOALS);
    let waits = start(&mut jobs, GOALS);
    park(&mut jobs, done, 1, 0);
    park(&mut jobs, stopped, 1, 0);
    park(&mut jobs, waits, 1, 0);
    assert_eq!(jobs.let_go(1_000), []);
    let request = jobs.jobs[&done].queued.unwrap();
    jobs.finish(request, String::from("ok x"));
    stop(&mut jobs, GOALS, stopped);
    let mut gone = jobs.let_go(2_000);
    gone.sort_by_key(|(ticket, _)| *ticket);
    assert_eq!(gone, [(done, Place::Ram), (stopped, Place::Ram)]);
    // A job that ended keeps nothing new.
    assert_eq!(jobs.park(done, MIB, jobs.now_ms), Park::To(Place::Cold));
    // Restored at 5 min and kept again: still 10 minutes from the first time.
    assert_eq!(jobs.unkeep(waits), Some(Place::Ram));
    park(&mut jobs, waits, 1, 300_000);
    assert_eq!(jobs.let_go(KEEP_MS - 1), []);
    assert_eq!(jobs.let_go(KEEP_MS), [(waits, Place::Ram)]);
    // Started again from its prompt, its new state counts from then.
    jobs.from_prompt(waits);
    park(&mut jobs, waits, 1, KEEP_MS + 1_000);
    assert_eq!(jobs.let_go(KEEP_MS + 2_000), []);
    assert_eq!(jobs.let_go(2 * KEEP_MS + 1_000), [(waits, Place::Ram)]);
}

/// Past KEEP_MS a job whose answer gave way may not carry on from anywhere,
/// its slot alone included: its age runs from the first give-way, a later
/// give-way or keeping does not start it again, and only a run from its prompt
/// does.
#[test]
fn past_ten_minutes_an_answer_held_only_in_its_slot_starts_again() {
    let mut jobs = jobs(0);
    let t = start(&mut jobs, GOALS);
    jobs.gave_way(t, 0);
    assert!(!jobs.expired(t, KEEP_MS - 1));
    jobs.gave_way(t, 300_000);
    park(&mut jobs, t, 1, 400_000);
    assert!(jobs.expired(t, KEEP_MS));
    assert_eq!(jobs.let_go(KEEP_MS), [(t, Place::Spill)]);
    // Still expired after the let-go: nothing starts its age again but a run
    // from its prompt.
    jobs.gave_way(t, KEEP_MS + 1);
    assert!(jobs.expired(t, KEEP_MS + 1));
    jobs.from_prompt(t);
    jobs.gave_way(t, KEEP_MS + 2);
    assert!(!jobs.expired(t, KEEP_MS + 3));
}

/// A job that ended is never spilled to make room: its snapshot is let go,
/// and a live one's gives way instead.
#[test]
fn a_dead_jobs_snapshot_is_let_go_not_spilled() {
    let mut jobs = jobs(100);
    let dead = start(&mut jobs, GOALS);
    let live = start(&mut jobs, GOALS);
    let coming = start(&mut jobs, GOALS);
    park(&mut jobs, dead, 40, 0);
    park(&mut jobs, live, 40, 1);
    stop(&mut jobs, GOALS, dead);
    assert_eq!(
        jobs.park(coming, 40 * MIB, jobs.now_ms),
        Park::Demote {
            ticket: live,
            to: Place::Spill
        }
    );
    assert_eq!(jobs.let_go(2), [(dead, Place::Ram)]);
}

/// Moving a state in or out is not the job's model work: it does not count
/// toward its time per request.
#[test]
fn time_off_the_model_is_not_run_time() {
    let mut jobs = jobs(0);
    let t = start(&mut jobs, GOALS);
    let at = |ms| Now { ms, day: 1 };
    assert_eq!(jobs.next_job(at(1_000)).map(|(t, _)| t), Some(t));
    jobs.off_model(700);
    jobs.off_model(300);
    jobs.ran(t, 1, at(11_000), None);
    assert_eq!(jobs.job(t).map(|job| job.ran_ms), Some(9_000));
}

/// The bound holds with the loop's slack: an answer stops carrying on at
/// KEEP_MS, and is let go at the next turn, at most TURN_MS later, before
/// KEPT_MS. A state past its time is dropped, never spilled: kept anew, or to
/// make room in the pool.
#[test]
fn an_expired_state_is_dropped_never_spilled() {
    let mut jobs = jobs(100);
    let old = start(&mut jobs, GOALS);
    let new = start(&mut jobs, GOALS);
    park(&mut jobs, old, 60, 0);
    jobs.gave_way(new, KEEP_MS);
    jobs.now_ms = KEEP_MS;
    assert_eq!(
        jobs.park(new, 60 * MIB, jobs.now_ms),
        Park::Demote {
            ticket: old,
            to: Place::Cold
        }
    );
    jobs.gave_way(old, 0);
    assert_eq!(jobs.park(old, MIB, jobs.now_ms), Park::To(Place::Cold));
}

/// park reads the caller's clock, not the one the job's run began on: a state
/// resumed just before KEEP_MS that gives way after it is dropped, not kept.
#[test]
fn park_reads_the_clock_it_is_given() {
    let mut jobs = jobs(512);
    let t = start(&mut jobs, GOALS);
    jobs.gave_way(t, 0);
    let at = |ms| Now { ms, day: 1 };
    assert_eq!(jobs.next_job(at(KEEP_MS - 1_000)).map(|(t, _)| t), Some(t));
    // The run began before KEEP_MS; it gives way after.
    assert_eq!(jobs.park(t, MIB, KEEP_MS - 1_000), Park::To(Place::Ram));
    assert_eq!(jobs.park(t, MIB, KEEP_MS + 5_000), Park::To(Place::Cold));
}
