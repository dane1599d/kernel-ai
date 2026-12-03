//! Packaged agents in llm (ADR 0013 sections 2 and 6; row P3): `agent-add
//! <badge>` with the agent's manifest on the lines after holds that badge's
//! jobs to the manifest's class and budgets, as [`Agent::packaged`] reads them.
//!
//! - **Who may.** Only `kai`'s route: the shell holds the roster, which mints a
//!   packaged agent's badge at install (`agentid::Roster::install`), and the
//!   kernel stamps that badge on the agent's own routes. No agent adds itself or
//!   another, nor raises its own budgets, and badge 0's services add none.
//! - **Which badges.** Never a built-in's (`kai`, `goals`, `index`, `maint`),
//!   whose class and budgets are llm's own, nor one past `u32`.
//! - **The manifest** is read as [`kaiagent::Manifest::parse`] reads it at
//!   install, so a manifest refused there is refused here, in its words.
//! - **Again** on the same badge with the same name is an upgrade: the new
//!   budgets hold from now, and what it used today stays used. A badge another
//!   name holds is refused: one badge, one name in every refusal llm gives.
//! - **A name on a newer badge** is the same package installed again after
//!   the roster retired it, since the roster never hands out a badge twice:
//!   the old badge's jobs and budgets go, and its routes are answered as an
//!   unknown agent's. A name on an older badge than the one holding it is
//!   refused.
//! - **`agent-retire <badge>`** (P4c-1), `kai`'s route only: the shell retired
//!   the badge from its roster (a remove, or a roster entry with no package at
//!   start), so its jobs, budgets and name go, and its place with them, and
//!   it is never added again. A badge llm does not hold is `ok` and changes
//!   nothing: the shell sends it whatever llm heard, and after a reboot a
//!   badge it retires may be above one it adds back next.
//!   Only the start's reconcile sends it so far: the shell's own retire
//!   (`retire_agent`) does not tell llm until P4c-2's remove, so until then
//!   a name retired that way holds one of the [`MAX_PACKAGED`] places, and
//!   its badge is still served, until llm restarts.
//! - **No badge twice, here too.** A badge at or below the highest llm was
//!   given, that no name holds, was retired and is refused, so never reusing
//!   a badge does not rest on the shell's roster alone.
//! - **Background, for now.** Every packaged agent runs in the background
//!   class, an `interactive` one too: ADR 0013 gives that class only while its
//!   window or panel entry is open, and nothing tells llm so yet (P4's, or the
//!   panel's).

use super::{BUILTIN, Jobs, KAI, builtin_name};
use crate::{Agent, AgentId, Class};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// The most packaged agents llm holds budgets for: the roster's own bound
/// (`agentid::MAX_PACKAGED`).
pub const MAX_PACKAGED: usize = 32;

impl Jobs {
    /// Answers `agent-add` from the route with badge `from`: badge `badge` held
    /// to `manifest`.
    pub(super) fn add(&mut self, from: u64, badge: u64, manifest: &str) -> String {
        if from != KAI {
            return String::from("err only the shell adds agents");
        }
        if badge == 0 || badge == KAI || BUILTIN.iter().any(|(b, ..)| *b == badge) {
            return format!("err badge {badge} is not a packaged agent's");
        }
        let Ok(id) = u32::try_from(badge) else {
            return format!("err badge {badge} is not a packaged agent's");
        };
        let manifest = match kaiagent::Manifest::parse(manifest) {
            Ok(manifest) => manifest,
            Err(refusal) => return format!("err the manifest: {refusal}"),
        };
        let held = self
            .names
            .iter()
            .find(|(b, n)| **n == manifest.id && **b != badge)
            .map(|(b, _)| *b);
        if let Some(other) = held.filter(|other| *other > badge) {
            return format!("err {} is badge {other}'s", manifest.id);
        }
        match self.names.get(&badge) {
            Some(name) if *name != manifest.id => {
                return format!("err badge {badge} is {name}'s");
            }
            None if badge <= self.highest => {
                return format!("err badge {badge} was retired");
            }
            // A reinstall's old badge gives up its place.
            None if self.names.len() - usize::from(held.is_some()) >= MAX_PACKAGED => {
                return format!("err {MAX_PACKAGED} agents are added already");
            }
            _ => {}
        }
        if let Some(old) = held {
            self.retire(old);
        }
        let agent = Agent {
            class: Class::Background,
            ..Agent::packaged(AgentId(id), &manifest, 1)
        };
        self.sched.set_agent(agent);
        self.names.insert(badge, manifest.id.to_string());
        self.highest = self.highest.max(badge);
        String::from("ok")
    }

    /// Answers `agent-retire` from the route with badge `from`.
    pub(super) fn retire_packaged(&mut self, from: u64, badge: u64) -> String {
        if from != KAI {
            return String::from("err only the shell retires agents");
        }
        if badge == 0 || badge == KAI || BUILTIN.iter().any(|(b, ..)| *b == badge) {
            return format!("err badge {badge} is not a packaged agent's");
        }
        if self.names.contains_key(&badge) {
            self.retire(badge);
        }
        String::from("ok")
    }

    /// Drops retired badge `badge`: its jobs, its scheduler state, its name.
    fn retire(&mut self, badge: u64) {
        let tickets: Vec<u64> = self
            .jobs
            .iter()
            .filter(|(_, job)| job.badge == badge)
            .map(|(ticket, _)| *ticket)
            .collect();
        for ticket in tickets {
            self.drop_job(ticket);
        }
        self.instances.remove(&badge);
        self.names.remove(&badge);
        self.sched.remove_agent(AgentId(badge as u32));
    }

    /// The name llm gives the agent with `badge` in its refusals: a built-in's,
    /// a packaged agent's, else `this agent`.
    pub(super) fn name_of(&self, badge: u64) -> String {
        builtin_name(badge)
            .map(String::from)
            .or_else(|| self.names.get(&badge).cloned())
            .unwrap_or_else(|| String::from("this agent"))
    }
}
