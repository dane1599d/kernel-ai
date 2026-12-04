//! The `maint` agent's rules (ADR 0013 section 7; row X1 of
//! `docs/plans/agents-os.md`): it reads the machine's health and proposes, and
//! it applies nothing. A proposal is a line for the panel and a read the person
//! may run (`ps`); every change still goes through the one door, at its own tier,
//! from the person's line. So this crate has no call to make, and holds no handle.
//!
//! What it watches, as the OS half feeds it: the supervisor's records of the
//! services ([`Watch::poll`], which `maint` runs), or a [`Signal`] of one event
//! ([`Watch::observe`]). A crash loop is [`LOOP_RESTARTS`] restarts by the
//! supervisor's policy within [`LOOP_WINDOW_MS`]: one proposal names it, and the
//! same service is not proposed again for [`COOLDOWN_MS`], so a loop cannot
//! flood the panel. A service the supervisor gave up on is proposed once too.
//! The machine's own numbers are read too: the CPUs' load from SCHED_STATS
//! ([`Watch::load`]) and the local model's state from `health` ([`Watch::model`]),
//! each proposed once an hour at most when it stays bad. Both are summaries the
//! shell makes; nothing in them names a protected service.
//! [`Signal::Fault`], a fault a service reported, comes from the action log's
//! system events (`S` records) whose owner is a service `maint` can see listed.
//!
//! The names come from the supervisor's records, not from a model or a file, but
//! they are held to a service name's shape all the same, and what is kept is
//! bounded: at most [`MAX_SERVICES`] services, and per service only the restarts
//! inside the window.

#![no_std]

extern crate alloc;

use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::format;
use alloc::string::String;

/// Restarts within [`LOOP_WINDOW_MS`] that make a crash loop.
pub const LOOP_RESTARTS: usize = 3;
/// The window a crash loop is counted in: 10 minutes.
pub const LOOP_WINDOW_MS: u64 = 10 * 60 * 1000;
/// How long after a proposal the same service is not proposed again: an hour.
pub const COOLDOWN_MS: u64 = 60 * 60 * 1000;
/// How long a proposal that could not be shown waits before it is made again.
pub const RETRY_MS: u64 = 30_000;
/// The most services watched at once; a new one past it is not watched.
pub const MAX_SERVICES: usize = 64;
/// The longest service name kept.
pub const MAX_NAME: usize = 32;
/// How long the local model must have been unable to run before it is proposed
/// about: a minute (it is also unable while it waits for its file, so not less).
pub const MODEL_FAILED_MS: u64 = 60_000;

/// What the OS half saw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Signal {
    /// The supervisor restarted `service` at `at_ms`.
    Restart { service: String, at_ms: u64 },
    /// `service` reported a fault at `at_ms` (an `S` record, a panic it logged).
    Fault { service: String, at_ms: u64 },
    /// The supervisor stopped restarting `service`, at `at_ms`.
    GaveUp { service: String, at_ms: u64 },
}

/// Why `maint` proposes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    CrashLoop,
    Fault,
    /// The supervisor stopped restarting the service: too many restarts, too fast.
    GaveUp,
    /// The CPUs stayed busy ([`Watch::load`]).
    Busy,
    /// The local model could not run ([`Watch::model`]).
    ModelFailed,
}

/// A line for the panel, and the read the person may run. Never an action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proposal {
    pub service: String,
    pub why: Why,
    pub line: String,
    /// A read the person may type: `ps`, which lists the running services.
    pub read: String,
}

/// A service name as the supervisor's plan has it: 1 to [`MAX_NAME`] of `a-z`,
/// `0-9`, `-` and `_`.
pub fn is_service_name(name: &str) -> bool {
    (1..=MAX_NAME).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// What `maint` has seen.
#[derive(Clone, Debug, Default)]
pub struct Watch {
    /// Each service's restarts inside the window, oldest first.
    restarts: BTreeMap<String, VecDeque<u64>>,
    /// When each service was last proposed.
    proposed: BTreeMap<String, u64>,
    /// The newest restart time seen for each service ([`Watch::poll`]), so a
    /// restart the supervisor lists again is counted once.
    last_restart: BTreeMap<String, u64>,
    /// Services the supervisor had given up on at the last poll.
    gave_up: BTreeSet<String>,
    /// The time of the last poll, on the supervisor's clock.
    now_ms: u64,
    /// Until when a service whose proposal could not be shown is not proposed
    /// again, so a failing post is not tried every poll.
    retry_at: BTreeMap<String, u64>,
    /// What counts as busy, and for how long ([`Limits`]).
    limits: Limits,
    /// Since when the CPUs have been over the limit, in a row of samples.
    busy_since: Option<u64>,
    /// Since when the local model has not been able to run, in a row of reads.
    model_since: Option<u64>,
}

impl Watch {
    pub fn new() -> Self {
        Self::default()
    }

    /// A watch with other limits for the machine's load.
    pub fn with_limits(limits: Limits) -> Self {
        Self {
            limits,
            ..Self::default()
        }
    }

    /// Takes `signal` in: a proposal when it makes one.
    pub fn observe(&mut self, signal: Signal) -> Option<Proposal> {
        let (service, at_ms, why) = match signal {
            Signal::Restart { service, at_ms } => (service, at_ms, Why::CrashLoop),
            Signal::Fault { service, at_ms } => (service, at_ms, Why::Fault),
            Signal::GaveUp { service, at_ms } => (service, at_ms, Why::GaveUp),
        };
        if !is_service_name(&service) {
            return None;
        }
        if why == Why::CrashLoop && !self.count_restart(&service, at_ms) {
            return None;
        }
        self.propose(service, at_ms, why)
    }

    /// Counts a restart: whether the service is now in a crash loop.
    fn count_restart(&mut self, service: &str, at_ms: u64) -> bool {
        if !self.restarts.contains_key(service) && self.restarts.len() >= MAX_SERVICES {
            return false;
        }
        let seen = self.restarts.entry(String::from(service)).or_default();
        // A clock that went back counts as now: the window is never longer.
        let at_ms = seen.back().map_or(at_ms, |last| at_ms.max(*last));
        seen.push_back(at_ms);
        while seen
            .front()
            .is_some_and(|first| at_ms - first >= LOOP_WINDOW_MS)
        {
            seen.pop_front();
        }
        while seen.len() > LOOP_RESTARTS {
            seen.pop_front();
        }
        seen.len() >= LOOP_RESTARTS
    }

    fn propose(&mut self, service: String, at_ms: u64, why: Why) -> Option<Proposal> {
        if self.waiting_to_retry(&service) {
            return None;
        }
        if self
            .proposed
            .get(&service)
            .is_some_and(|last| at_ms.saturating_sub(*last) < COOLDOWN_MS)
        {
            return None;
        }
        // The machine's own names (`!cpu`, `!model`) are not services: they are not
        // counted in the cap, and the cap does not stop them.
        let machine = service.starts_with('!');
        let services = self.proposed.keys().filter(|k| !k.starts_with('!')).count();
        if !machine && !self.proposed.contains_key(&service) && services >= MAX_SERVICES {
            return None;
        }
        self.proposed.insert(service.clone(), at_ms);
        let line = match why {
            Why::CrashLoop => format!(
                "{service} restarted {LOOP_RESTARTS} times in {} minutes. See whether it is running with ps?",
                LOOP_WINDOW_MS / 60_000
            ),
            Why::Fault => format!("{service} reported a fault. See whether it is running with ps?"),
            Why::GaveUp => format!(
                "The supervisor gave up restarting {service}: it kept failing. See what is running with ps?"
            ),
            Why::Busy => format!(
                "The CPU has been over {}% busy for {} seconds. See what is running with ps?",
                self.limits.busy_permille / 10,
                self.limits.busy_ms / 1000
            ),
            Why::ModelFailed => format!(
                "The local model has not been able to run for {} seconds. See what is running with ps?",
                MODEL_FAILED_MS / 1000
            ),
        };
        Some(Proposal {
            read: String::from("ps"),
            service,
            why,
            line,
        })
    }

    /// A proposal that could not be shown is forgotten, give-up included, so the
    /// trouble is proposed again, after [`RETRY_MS`], rather than waiting out the
    /// cooldown or never.
    pub fn unpropose(&mut self, service: &str) {
        self.proposed.remove(service);
        self.gave_up.remove(service);
        if self.retry_at.len() < MAX_SERVICES || self.retry_at.contains_key(service) {
            self.retry_at
                .insert(String::from(service), self.now_ms + RETRY_MS);
        }
    }

    fn waiting_to_retry(&self, service: &str) -> bool {
        self.retry_at
            .get(service)
            .is_some_and(|until| self.now_ms < *until)
    }

    /// Services watched for restarts now.
    pub fn watched(&self) -> usize {
        self.restarts.len()
    }
}

mod machine;
pub use machine::Limits;
mod poll;
pub use poll::Seen;

#[cfg(test)]
mod tests;
