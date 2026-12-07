//! The search service's lease (S3a): who may take one, `go` only while it is
//! held, what takes it back, and what it is charged.

use super::*;
use crate::Config;
use std::string::ToString;

const GOALS: u64 = 2;
const INDEX: u64 = 3;

fn at(ms: u64) -> Now {
    Now { ms, day: 1 }
}

fn by(badge: u64) -> Caller {
    Caller {
        pid: 1_000 + badge,
        badge,
    }
}

/// `text` from `badge` at `ms`, as llm's loop hands it on.
fn say(jobs: &mut Jobs, badge: u64, text: &str, ms: u64) -> String {
    let command = parse(text).unwrap().unwrap();
    jobs.handle(by(badge), command, 40, 20, at(ms))
}

/// Index's lease for `tokens`: its ticket.
fn lease(jobs: &mut Jobs, tokens: u32) -> u64 {
    let reply = say(jobs, INDEX, &format!("agent-start lease {tokens}"), 0);
    reply.strip_prefix("ok ").unwrap().parse().unwrap()
}

fn check(jobs: &mut Jobs, ticket: u64, tokens: u32, ms: u64) -> String {
    say(jobs, INDEX, &format!("agent-lease {ticket} {tokens}"), ms)
}

#[test]
fn a_lease_and_its_checks_parse() {
    assert_eq!(
        parse("agent-start lease 412"),
        Ok(Some(Command::Start {
            kind: Kind::Lease,
            request: "412",
            max: None,
        }))
    );
    assert_eq!(
        parse("agent-lease 5 32"),
        Ok(Some(Command::Lease {
            ticket: 5,
            tokens: 32
        }))
    );
    assert_eq!(
        parse("agent-lease 5 0"),
        Ok(Some(Command::Lease {
            ticket: 5,
            tokens: 0
        }))
    );
    for bad in [
        "agent-start lease",
        "agent-start lease 0",
        "agent-start lease x",
        "agent-start lease 12 34",
        "agent-start lease +3",
        "agent-lease",
        "agent-lease 5",
        "agent-lease 5 -1",
        "agent-lease x 1",
        "agent-lease 5 4294967296",
        "agent-lease  5 1",
    ] {
        assert!(parse(bad).is_err(), "{bad:?}");
    }
    assert_eq!(Kind::Lease.word(), "lease");
    assert_eq!(Kind::Lease.shape(), Shape::Free);
}

#[test]
fn only_embedding_work_takes_a_lease() {
    let mut jobs = Jobs::new(Config::default(), 7);
    assert_eq!(
        say(&mut jobs, GOALS, "agent-start lease 64", 0),
        "err only embedding work takes a lease"
    );
    assert!(lease(&mut jobs, 64) > 0);
    // The person's route and the services' start none either.
    assert!(say(&mut jobs, KAI, "agent-start lease 64", 0).starts_with("err "));
}

/// No `go` before llm hands the lease out, `go` with each block's tokens while
/// held, `wait` once it is taken back (the block in flight then charged once),
/// and `ended` after `agent-stop`.
#[test]
fn go_only_while_held_and_the_checks_tokens_are_charged() {
    let mut jobs = Jobs::new(Config::default(), 7);
    let ticket = lease(&mut jobs, 128);
    // Waiting: tokens said now ran with no lease, and are not taken.
    assert_eq!(check(&mut jobs, ticket, 32, 10), "wait");
    assert_eq!(jobs.job(ticket).unwrap().used, 0);
    assert_eq!(jobs.lease_held(), None);
    let (next, job) = jobs.next_job(at(20)).unwrap();
    assert_eq!((next, job.kind), (ticket, Kind::Lease));
    assert_eq!(jobs.lease_held(), Some(ticket));
    // The check before the first block carries none.
    assert_eq!(check(&mut jobs, ticket, 0, 21), "go");
    assert_eq!(check(&mut jobs, ticket, 32, 350), "go");
    assert_eq!(check(&mut jobs, ticket, 32, 700), "go");
    // Another agent's badge never learns of it.
    assert_eq!(
        say(&mut jobs, GOALS, &format!("agent-lease {ticket} 0"), 701),
        "ended unknown ticket"
    );
    // Taken back: the 64 tokens the checks carried are charged, and it waits.
    assert_eq!(jobs.end_lease(ticket, at(710)), 64);
    assert_eq!(jobs.lease_held(), None);
    assert_eq!(jobs.job(ticket).unwrap().used, 64);
    // The block that was running then is charged with the next check, once.
    assert_eq!(check(&mut jobs, ticket, 32, 720), "wait");
    assert_eq!(jobs.job(ticket).unwrap().used, 96);
    assert_eq!(check(&mut jobs, ticket, 32, 730), "wait");
    assert_eq!(jobs.job(ticket).unwrap().used, 96);
    // Handed out again, it carries on; stopped by its holder, it is gone.
    assert_eq!(jobs.next_job(at(740)).unwrap().0, ticket);
    assert_eq!(check(&mut jobs, ticket, 0, 741), "go");
    assert_eq!(check(&mut jobs, ticket, 32, 1_060), "go");
    assert_eq!(jobs.end_lease(ticket, at(1_061)), 32);
    assert_eq!(jobs.job(ticket).unwrap().used, 128);
    assert_eq!(
        say(&mut jobs, INDEX, &format!("agent-stop {ticket}"), 1_062),
        "ok"
    );
    assert_eq!(check(&mut jobs, ticket, 0, 1_063), "ended unknown ticket");
    assert!(!jobs.waiting());
}

/// A check past the tokens the lease was started for is charged up to them,
/// and ends it; however big, it never overflows the day's count.
#[test]
fn a_lease_ends_at_the_tokens_it_was_started_for() {
    let mut jobs = Jobs::new(Config::default(), 7);
    let ticket = lease(&mut jobs, 64);
    jobs.next_job(at(0)).unwrap();
    assert_eq!(check(&mut jobs, ticket, 32, 1), "go");
    assert_eq!(
        check(&mut jobs, ticket, u32::MAX, 2),
        "ended the lease ran over its 64 tokens"
    );
    assert_eq!(jobs.lease_held(), None);
    // The loop's own end of it, after, says what the check charged.
    assert_eq!(jobs.end_lease(ticket, at(2)), 64);
    assert_eq!(jobs.end_lease(ticket, at(2)), 0);
    assert_eq!(check(&mut jobs, ticket, 0, 3), "ended unknown ticket");
    // Charged 64: a second lease's whole tokens still fit in a day's count.
    let again = lease(&mut jobs, 64);
    jobs.next_job(at(4)).unwrap();
    assert_eq!(check(&mut jobs, again, 64, 5), "go");
    assert_eq!(jobs.end_lease(again, at(6)), 64);
    // The late block of a lease already at its tokens is charged nothing.
    assert_eq!(check(&mut jobs, again, u32::MAX, 7), "wait");
    assert_eq!(jobs.job(again).unwrap().used, 64);
    // The scheduler's day count saturates.
    let index = crate::AgentId(INDEX as u32);
    jobs.scheduler().charge_whole(index, u32::MAX, at(8));
    jobs.scheduler().charge_whole(index, u32::MAX, at(8));
}

/// A lease held to its time per request is taken back, and ends at the next
/// pick, as any job does.
#[test]
fn a_lease_runs_out_of_its_time() {
    let mut jobs = Jobs::new(Config::default(), 7);
    let ticket = lease(&mut jobs, 64);
    jobs.next_job(at(0)).unwrap();
    assert_eq!(jobs.time_left_ms(ticket), REQUEST_MS);
    assert_eq!(check(&mut jobs, ticket, 32, 1), "go");
    // Checked before each block, as its holder does, to the last.
    assert_eq!(check(&mut jobs, ticket, 32, REQUEST_MS - 1), "go");
    jobs.end_lease(ticket, at(REQUEST_MS));
    assert_eq!(jobs.time_left_ms(ticket), 0);
    assert_eq!(check(&mut jobs, ticket, 0, REQUEST_MS + 1), "wait");
    assert!(jobs.next_job(at(REQUEST_MS + 2)).is_none());
    assert_eq!(
        check(&mut jobs, ticket, 0, REQUEST_MS + 3),
        "ended Timed out: the request from index ran over 120 s"
    );
}

/// The person's request and a job of a higher class each take the lease back:
/// the first stops the loop's run as any job's, the second outranks it.
#[test]
fn the_person_and_a_higher_class_take_the_lease_back() {
    let mut jobs = Jobs::new(Config::default(), 7);
    let ticket = lease(&mut jobs, 64);
    assert_eq!(jobs.next_job(at(0)).unwrap().0, ticket);
    // Its own checks go on; the person's request stops it.
    let own = format!("agent-lease {ticket} 32");
    assert_eq!(while_job(INDEX, &own, ticket, INDEX), WhileJob::Answer);
    assert_eq!(
        while_job(KAI, "act what time is it", ticket, INDEX),
        WhileJob::Stop
    );
    assert_eq!(while_job(NO_AGENT, "new", ticket, INDEX), WhileJob::Stop);
    // goals' ask outranks it, and runs before it once it is taken back.
    assert!(!jobs.outranked(ticket));
    assert!(say(&mut jobs, GOALS, "agent-start ask hi", 5).starts_with("ok "));
    assert!(jobs.outranked(ticket));
    assert_eq!(check(&mut jobs, ticket, 32, 6), "go");
    jobs.end_lease(ticket, at(7));
    assert_eq!(check(&mut jobs, ticket, 0, 8), "wait");
    let (next, job) = jobs.next_job(at(9)).unwrap();
    assert_eq!((job.badge, job.kind), (GOALS, Kind::Ask));
    assert_ne!(next, ticket);
    assert_eq!(check(&mut jobs, ticket, 0, 10), "wait");
}

/// A lease nobody checks for [`LEASE_UNUSED_MS`] ends: other agents' jobs do
/// not wait on a holder that stopped or went.
#[test]
fn an_unused_lease_ends() {
    let mut jobs = Jobs::new(Config::default(), 7);
    let ticket = lease(&mut jobs, 64);
    jobs.next_job(at(1_000)).unwrap();
    assert!(!jobs.lease_unused(1_000 + LEASE_UNUSED_MS - 1));
    assert_eq!(check(&mut jobs, ticket, 32, 2_000), "go");
    assert!(!jobs.lease_unused(2_000 + LEASE_UNUSED_MS - 1));
    assert!(jobs.lease_unused(2_000 + LEASE_UNUSED_MS));
    assert_eq!(jobs.end_lease(ticket, at(2_000 + LEASE_UNUSED_MS)), 32);
    assert_eq!(
        check(&mut jobs, ticket, 32, 8_000),
        "ended the lease went unused"
    );
    assert_eq!(check(&mut jobs, ticket, 0, 8_001), "ended unknown ticket");
    assert!(!jobs.waiting());
}

#[test]
fn a_check_on_another_kinds_ticket_is_refused() {
    let mut jobs = Jobs::new(Config::default(), 7);
    let asked = say(&mut jobs, INDEX, "agent-start ask hi", 0);
    let ticket: u64 = asked.strip_prefix("ok ").unwrap().parse().unwrap();
    assert_eq!(
        check(&mut jobs, ticket, 0, 1),
        "err agent-lease takes a lease's ticket"
    );
    assert_eq!(check(&mut jobs, 999, 0, 1), "ended unknown ticket");
    assert_eq!(lease_tokens(" 12 "), Some(12));
    assert_eq!(lease_tokens("0"), None);
    assert_eq!(lease_tokens("1x").map(|n| n.to_string()), None);
}
