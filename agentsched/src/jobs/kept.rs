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

    /// Where job `ticket`'s state of `bytes` goes as it leaves its slot. A job
    /// that no longer waits keeps nothing.
    pub fn park(&self, ticket: u64, bytes: u64) -> Park {
        let Some(job) = self.jobs.get(&ticket).filter(|job| job.queued.is_some()) else {
            return Park::To(Place::Cold);
        };
        if bytes == 0 {
            return Park::To(Place::Cold);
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
        let class = self.class(job.badge);
        match self.demotable(class, ticket) {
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
        let class = self.class(badge);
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
    /// [`KEPT_MS`] or longer. They are no longer kept here; llm frees them.
    pub fn let_go(&mut self, now_ms: u64) -> Vec<(u64, Place)> {
        let gone: Vec<(u64, Place)> = self
            .kept
            .iter()
            .filter(|(ticket, k)| {
                let waits = self.jobs.get(ticket).is_some_and(|j| j.queued.is_some());
                !waits || now_ms.saturating_sub(k.kept_ms) >= KEPT_MS
            })
            .map(|(ticket, k)| (*ticket, k.place))
            .collect();
        for (ticket, _) in &gone {
            self.kept.remove(ticket);
        }
        let jobs = &self.jobs;
        self.since.retain(|ticket, since| {
            jobs.get(ticket).is_some_and(|j| j.queued.is_some())
                && now_ms.saturating_sub(*since) < KEPT_MS
        });
        gone
    }

    /// The pool's snapshots' bytes, `badge`'s alone or all.
    pub fn ram_bytes(&self, badge: Option<u64>) -> u64 {
        self.kept
            .values()
            .filter(|k| k.place == Place::Ram && badge.is_none_or(|b| b == k.badge))
            .map(|k| k.bytes)
            .sum()
    }

    fn class(&self, badge: u64) -> Class {
        self.sched
            .class_of(AgentId(badge as u32))
            .unwrap_or(Class::Index)
    }

    /// The pool's snapshot that gives way to a state of `class`: an idle
    /// holder's first (its job waited [`IDLE_HOLD_MS`]), then the lowest class,
    /// then the least recently kept; never one of a higher class than `class`.
    fn demotable(&self, class: Class, coming: u64) -> Option<u64> {
        self.kept
            .iter()
            .filter(|(ticket, k)| k.place == Place::Ram && k.class >= class && **ticket != coming)
            .min_by_key(|(ticket, k)| {
                let idle = self.now_ms.saturating_sub(k.kept_ms) >= IDLE_HOLD_MS;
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
