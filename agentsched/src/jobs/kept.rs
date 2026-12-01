//! Where the answers of jobs that gave way are kept (ADR 0013 section 2; row F4
//! of `docs/plans/agents-os.md`). F3 kept a job's answer only in its own slot;
//! here it may also leave the slot, by the ADR's ladder:
//!
//! 1. its own slot, while nothing else took it (llm's `Partway::held_by`);
//! 2. a RAM snapshot in the pool, within the pool's bytes and the agent's share;
//! 3. a spill file in the `kai-cache` region;
//! 4. dropped, prefilled again from its prompt.
//!
//! A state that must leave its slot goes as far up the ladder as fits. A full
//! pool demotes a snapshot first: one whose job waited over [`IDLE_HOLD_MS`]
//! (an idle holder), then the lowest class, then the least recently kept; never
//! one of a higher class than the state coming in. An agent over its pool share
//! spills its own state instead. The person's requests have no state here: the
//! pool holds only agents' answers, and its bytes are llm's to give.
//!
//! **Forgetting really forgets.** A kept state goes when its job ends, however
//! it ends, and none is kept past [`KEPT_MS`], the 10 minutes a forgotten memory
//! can be brought back (`kaimem::FORGET_UNDO_NS`): a memory in a prompt is never
//! in a snapshot after its purge. llm scrubs a spill file it lets go.

use super::Jobs;
use crate::{AgentId, Class, IDLE_HOLD_MS, Place};
use alloc::vec::Vec;

/// The longest a state is kept: 10 minutes, `kaimem::FORGET_UNDO_NS`.
pub const KEPT_MS: u64 = 600_000;
/// The longest stretch of llm's loop between two let-goes. llm lets go at
/// every turn's start and again as an agent's run ends, before the request
/// that stopped it is served, so a stretch holds one agent's run (its 120 s,
/// [`crate::REQUEST_MS`], with its state's moves of a few seconds) or one of
/// the person's requests (at most two of the shell's 70 s rounds), never both;
/// with room.
pub const TURN_MS: u64 = 180_000;
const _: () = assert!(KEEP_MS + TURN_MS == KEPT_MS && TURN_MS > crate::REQUEST_MS + 30_000);
/// How long an answer may carry on after it first gave way: [`KEPT_MS`] less
/// a turn, so that, let go at the turn after it expires, no state is kept
/// [`KEPT_MS`].
pub const KEEP_MS: u64 = KEPT_MS - TURN_MS;

/// A job's state out of its slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Kept {
    badge: u64,
    class: Class,
    bytes: u64,
    place: Place,
    kept_ms: u64,
}

/// Where a state leaving its slot goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Park {
    /// Keep it here ([`Place::Ram`], [`Place::Spill`] or [`Place::Cold`]).
    To(Place),
    /// First move the pool's snapshot of job `ticket` to `to` (a spill file or
    /// nowhere), then ask again.
    Demote { ticket: u64, to: Place },
}

impl Jobs {
    /// The pool's bytes: what llm has for it, up to `kvstore::MAX_POOL_BYTES`.
    /// Pool bytes of 0 send every state to a spill file.
    pub fn set_pool_bytes(&mut self, bytes: u64) {
        self.pool_bytes = bytes;
    }

    /// Whether states may go to a spill file: llm found the region.
    pub fn set_spill(&mut self, spill: bool) {
        self.spill = spill;
    }

    /// Where job `ticket`'s state of `bytes` goes as it leaves its slot at
    /// `now_ms`, the caller's clock. A job that no longer waits keeps nothing,
    /// nor one past its time.
    pub fn park(&self, ticket: u64, bytes: u64, now_ms: u64) -> Park {
        let Some(job) = self.jobs.get(&ticket).filter(|job| job.queued.is_some()) else {
            return Park::To(Place::Cold);
        };
        if bytes == 0 || self.expired(ticket, now_ms) {
            return Park::To(Place::Cold);
        }
        // A snapshot past its time is dropped to make room, never spilled.
        if let Some(old) = self
            .kept
            .iter()
            .find(|(t, k)| k.place == Place::Ram && self.expired(**t, now_ms))
            .map(|(t, _)| *t)
            .filter(|_| self.ram_bytes(None) + bytes > self.pool_bytes)
        {
            return Park::Demote {
                ticket: old,
                to: Place::Cold,
            };
        }
        let agent = AgentId(job.badge as u32);
        let share = self.sched.agents.get(&agent).and_then(|a| a.agent.budgets);
        let share = share.map(|b| u64::from(b.pool_mib) << 20);
        if share.is_some_and(|share| self.ram_bytes(Some(job.badge)) + bytes > share) {
            return Park::To(self.beyond_ram());
        }
        if self.ram_bytes(None) + bytes <= self.pool_bytes {
            return Park::To(Place::Ram);
        }
        let class = self.class(ticket);
        match self.demotable(class, ticket, now_ms) {
            Some(snapshot) => Park::Demote {
                ticket: snapshot,
                to: self.beyond_ram(),
            },
            None => Park::To(self.beyond_ram()),
        }
    }

    /// Job `ticket`'s state is now at `place`, `bytes` of it, as of `now_ms`.
    /// [`Place::Slot`] or [`Place::Cold`] keeps nothing here.
    pub fn kept(&mut self, ticket: u64, place: Place, bytes: u64, now_ms: u64) {
        let badge = match self.jobs.get(&ticket) {
            Some(job) if matches!(place, Place::Ram | Place::Spill) => job.badge,
            _ => {
                self.kept.remove(&ticket);
                return;
            }
        };
        let class = self.class(ticket);
        // Its age runs from when it was first kept, through restores, until
        // the job starts again from its prompt (`Jobs::from_prompt`).
        let kept_ms = *self.since.entry(ticket).or_insert(now_ms);
        self.kept.insert(
            ticket,
            Kept {
                badge,
                class,
                bytes,
                place,
                kept_ms,
            },
        );
    }

    /// Job `ticket`'s answer gave way as of `now_ms`: its state's age starts
    /// now, if it has not already, wherever it is kept, its slot alone too.
    pub fn gave_way(&mut self, ticket: u64, now_ms: u64) {
        self.since.entry(ticket).or_insert(now_ms);
        self.last_gave = Some(ticket);
    }

    /// Whether job `ticket`'s state is [`KEEP_MS`] old or older: it may not
    /// carry on, from its slot or anywhere, and starts again from its prompt
    /// (which starts its age again, [`Jobs::from_prompt`]).
    pub fn expired(&self, ticket: u64, now_ms: u64) -> bool {
        self.since
            .get(&ticket)
            .is_some_and(|since| now_ms.saturating_sub(*since) >= KEEP_MS)
    }

    /// Where job `ticket`'s state is kept, if out of its slot.
    pub fn kept_at(&self, ticket: u64) -> Option<Place> {
        self.kept.get(&ticket).map(|k| k.place)
    }

    /// Takes job `ticket`'s state back as it runs again: where it was.
    pub fn unkeep(&mut self, ticket: u64) -> Option<Place> {
        self.kept.remove(&ticket).map(|k| k.place)
    }

    /// The states to let go now, and where each is: every one whose job no
    /// longer waits (it finished, ended or was stopped), and every one kept
    /// [`KEEP_MS`] or longer. They are no longer kept here; llm frees them.
    /// An expired job keeps its age until it starts again from its prompt, so
    /// a state held in its slot alone cannot carry on past it either.
    pub fn let_go(&mut self, now_ms: u64) -> Vec<(u64, Place)> {
        let gone: Vec<(u64, Place)> = self
            .kept
            .iter()
            .filter(|(ticket, _)| !self.waits(**ticket) || self.expired(**ticket, now_ms))
            .map(|(ticket, k)| (*ticket, k.place))
            .collect();
        for (ticket, _) in &gone {
            self.kept.remove(ticket);
        }
        let jobs = &self.jobs;
        self.since
            .retain(|ticket, _| jobs.get(ticket).is_some_and(|j| j.queued.is_some()));
        gone
    }

    /// Whether job `ticket` still waits to run.
    pub fn waits(&self, ticket: u64) -> bool {
        self.jobs.get(&ticket).is_some_and(|j| j.queued.is_some())
    }

    /// Time the running job spent off the model (moving its state in or out):
    /// it does not count toward its [`crate::REQUEST_MS`], which counts model
    /// work alone.
    pub fn off_model(&mut self, ms: u64) {
        if let Some((_, _, began)) = &mut self.running {
            *began = began.saturating_add(ms);
        }
    }

    /// The pool's snapshots' bytes, `badge`'s alone or all.
    pub fn ram_bytes(&self, badge: Option<u64>) -> u64 {
        self.kept
            .values()
            .filter(|k| k.place == Place::Ram && badge.is_none_or(|b| b == k.badge))
            .map(|k| k.bytes)
            .sum()
    }

    /// The class job `ticket` waits in (its request's, the scheduler's one
    /// source); the lowest for one that no longer waits.
    pub(super) fn class(&self, ticket: u64) -> Class {
        self.jobs
            .get(&ticket)
            .and_then(|job| self.class_of(job))
            .unwrap_or(Class::Index)
    }

    /// The pool's snapshot that gives way to a state of `class`: an idle
    /// holder's first (its job waited [`IDLE_HOLD_MS`]), then the lowest class,
    /// then the least recently kept; never one of a higher class than `class`.
    fn demotable(&self, class: Class, coming: u64, now_ms: u64) -> Option<u64> {
        self.kept
            .iter()
            .filter(|(ticket, k)| {
                // A dead job's snapshot is let go, wiped, never spilled.
                k.place == Place::Ram
                    && k.class >= class
                    && **ticket != coming
                    && self.waits(**ticket)
            })
            .min_by_key(|(ticket, k)| {
                let idle = now_ms.saturating_sub(k.kept_ms) >= IDLE_HOLD_MS;
                (
                    core::cmp::Reverse(idle),
                    core::cmp::Reverse(k.class),
                    k.kept_ms,
                    **ticket,
                )
            })
            .map(|(ticket, _)| *ticket)
    }

    fn beyond_ram(&self) -> Place {
        match self.spill {
            true => Place::Spill,
            false => Place::Cold,
        }
    }
}

#[cfg(test)]
#[path = "kept_tests.rs"]
mod tests;
