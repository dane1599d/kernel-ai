//! The search service's lease (S3a; ADR 0013 section 4): the embedder runs in
//! `search`, not in llm, so file text never enters the process that holds a
//! network route, and llm's scheduler still decides when it may use the CPU.
//!
//! - `agent-start lease <tokens>` queues a job of the `index` class for one
//!   chunk's tokens; only an agent of that class may take one.
//! - llm's loop hands the lease out as it would run any job
//!   ([`Jobs::next_job`]), then keeps its own model off and answers requests.
//! - `agent-lease <ticket> <tokens>` is "still mine?", asked before every block
//!   the holder embeds, the first too, with the tokens it embedded since it last
//!   asked: `go` while the lease is held, `wait` while it waits for its turn, or
//!   `ended <why>`. Only `go` lets a block run: anything else, or no answer,
//!   and the holder stops (fail closed).
//! - The person's request, a job of a higher class, the job's time per request
//!   or [`LEASE_UNUSED_MS`] with no check takes the lease back: llm's loop stops
//!   handing out `go`, and the job waits again (or ends, when unused or out of
//!   time). The holder hears it at its next check, a block's end at most.
//! - The tokens the checks carry are charged to the agent's day and turn among
//!   its class, as a run's are ([`Jobs::end_lease`]), up to the tokens the
//!   lease was started for: a check past them ends it (`ended the lease ran
//!   over its N tokens`). The first check after a take-back carries the block
//!   that ran past the last `go`, and is charged too. `agent-stop` ends it.

use super::{Command, Jobs, Kind};
use crate::{Class, Now};
use alloc::format;
use alloc::string::String;

/// How long a held lease may go with no check before llm takes it back and
/// ends its job: a block of the 0.6B embedder takes about 333 ms in the guest
/// (S13-3, 96 tokens/s), so a holder that stays silent this long has stopped or
/// gone, and other agents' jobs must not wait on it.
pub const LEASE_UNUSED_MS: u64 = 5_000;

/// The lease the loop handed out: its job, the tokens its checks carried, and
/// when it was last checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Held {
    ticket: u64,
    tokens: u32,
    checked_ms: u64,
}

impl Held {
    pub(super) fn new(ticket: u64, now_ms: u64) -> Self {
        Self {
            ticket,
            tokens: 0,
            checked_ms: now_ms,
        }
    }
}

/// A lease's tokens in `agent-start lease <tokens>`: whole digits above 0.
pub fn lease_tokens(request: &str) -> Option<u32> {
    let request = request.trim();
    request
        .parse::<u32>()
        .ok()
        .filter(|&n| n > 0 && request.bytes().all(|b| b.is_ascii_digit()))
}

/// `agent-lease <ticket> <tokens>`.
pub(super) fn parse(rest: &str) -> Result<Command<'static>, String> {
    let digits = |word: &str| {
        word.parse::<u64>()
            .ok()
            .filter(|_| !word.is_empty() && word.bytes().all(|b| b.is_ascii_digit()))
    };
    let (ticket, tokens) = rest.split_once(' ').unwrap_or((rest, ""));
    match (digits(ticket), digits(tokens).map(u32::try_from)) {
        (Some(ticket), Some(Ok(tokens))) => Ok(Command::Lease { ticket, tokens }),
        _ => Err(format!(
            "agent-lease takes a ticket and the tokens since the last check, not {rest:?}"
        )),
    }
}

impl Jobs {
    /// Why `badge` may not start a job of `kind`, in llm's words: a lease is
    /// embedding work's alone.
    pub(super) fn lease_refused(&mut self, badge: u64, kind: Kind) -> Option<String> {
        let class = self.sched.class_of(crate::AgentId(badge as u32));
        (kind == Kind::Lease && class != Some(Class::Index))
            .then(|| String::from("err only embedding work takes a lease"))
    }

    /// `agent-lease`: `go` while `badge`'s lease `ticket` is held, after its
    /// `tokens` are counted; `wait` while it waits; `ended <why>` once it ended,
    /// which forgets it, as `agent-take` does a done job's answer. A check
    /// that takes the lease past the tokens it was started for is charged up to
    /// them and ends it. The first check after the loop took the lease back
    /// carries the block that ran past its last `go`: charged too, once.
    pub(super) fn lease_check(&mut self, badge: u64, ticket: u64, tokens: u32, now: Now) -> String {
        let Some(job) = self.mine(badge, ticket) else {
            return String::from("ended unknown ticket");
        };
        if job.kind != Kind::Lease {
            return String::from("err agent-lease takes a lease's ticket");
        }
        if job.done.is_some() {
            return self.forget(ticket);
        }
        let (declared, agent) = (lease_tokens(&job.request).unwrap_or(0), job.badge);
        let held = self.held.filter(|held| held.ticket == ticket);
        let spent = job.used.saturating_add(held.map_or(0, |held| held.tokens));
        let room = declared.saturating_sub(spent);
        let Some(mut held) = held else {
            // Taken back: the block in flight then is charged; any other
            // tokens said while not held ran without a lease, and none are taken.
            if self.taken_back == Some(ticket) {
                self.taken_back = None;
                let late = tokens.min(room);
                self.charge(ticket, late, now);
                self.sched.paid_late(crate::AgentId(agent as u32), late);
            }
            return String::from("wait");
        };
        held.tokens = held.tokens.saturating_add(tokens.min(room));
        held.checked_ms = now.ms;
        self.held = Some(held);
        if tokens > room {
            let charged = self.end_lease(ticket, now);
            self.ran_over = Some((ticket, charged));
            self.taken_back = None;
            if let Some(request) = self.jobs.get(&ticket).and_then(|job| job.queued) {
                let why = format!("the lease ran over its {declared} tokens");
                self.ended(request, &why);
            }
            return self.forget(ticket);
        }
        String::from("go")
    }

    /// Ended lease `ticket`'s words, and the ticket forgotten.
    fn forget(&mut self, ticket: u64) -> String {
        self.jobs
            .remove(&ticket)
            .and_then(|job| job.done)
            .unwrap_or_default()
    }

    /// The lease held, if any: its ticket.
    pub fn lease_held(&self) -> Option<u64> {
        self.held.map(|held| held.ticket)
    }

    /// Whether the held lease has gone [`LEASE_UNUSED_MS`] with no check by
    /// `now_ms`.
    pub fn lease_unused(&self, now_ms: u64) -> bool {
        self.held
            .is_some_and(|held| now_ms.saturating_sub(held.checked_ms) >= LEASE_UNUSED_MS)
    }

    /// The loop takes lease `ticket` back at `now`: the tokens its checks carried
    /// are charged as a run's ([`Jobs::ran`]), and it waits for its turn again.
    /// An unused one ends instead: its holder hears `ended` at its next check.
    /// The tokens charged; for one a check ended past its tokens, what that
    /// check charged, so the loop's run line says it.
    pub fn end_lease(&mut self, ticket: u64, now: Now) -> u32 {
        if let Some((_, charged)) = self.ran_over.take_if(|(over, _)| *over == ticket) {
            return charged;
        }
        let unused = self.lease_unused(now.ms);
        let tokens = match self.held {
            Some(held) if held.ticket == ticket => held.tokens,
            _ => 0,
        };
        self.ran(ticket, tokens, now, None);
        let queued = self.jobs.get(&ticket).and_then(|job| job.queued);
        match queued {
            Some(request) if unused => self.ended(request, "the lease went unused"),
            Some(_) => self.taken_back = Some(ticket),
            None => {}
        }
        tokens
    }
}
