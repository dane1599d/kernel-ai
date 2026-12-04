//! Removing a packaged agent, and undoing its install or its remove (agents
//! plan P4c-3; P4 design check decisions 4 and 5, findings 4, 16, 17 and 27).
//!
//! **Remove** (`remove <name>` typed, or the act model's `pkg_remove` at the
//! run tier) runs, as a remove does, and an agent's own step may not ask for
//! one. In this order:
//!
//! 1. **Revoke**: the roster entry goes ([`Shell::revoke_agent`]), so the door
//!    refuses its badge at once; its open asks are withdrawn and its waiting
//!    ones dropped; the file drops its line; llm is told `agent-retire`, again
//!    until it says `ok`. Nothing else refuses the old badge: the kernel's
//!    binding of it to its plan line lasts the boot.
//! 2. **Its memories** go to the trash, as `memory_forget_all` puts them:
//!    undo brings them back for 10 minutes, then the sweep drops them.
//! 3. **Stop**: `pkg`'s `agent-remove` switches the generation and withdraws
//!    it. If that fails, the revoke stands: the reply says it may still run,
//!    and the remove is sent again until `pkg` makes it.
//!
//! **Undo of a remove**, only for the same package: its manifest read again
//! from `pkg`, a **new** badge minted with the file saved first, llm told
//! (`agent-add`), `pkg`'s `switch-back`, then `agent-run` under the new
//! badge; then its memories, while the trash still holds them.
//! **Undo of an install**: the revoke, then `switch-back`, which withdraws it.
//! A redo of either is a new line of its own: an install asks.

use crate::actlog::{Change, Entry, Form, State};
use crate::tiers::Tier;
use crate::undo::{Inverse, MemoryUndo, Refused};
use crate::{Reply, Shell};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use kaimem::record::Scope;
use kaimem::store::Who;

/// Why an agent's step is refused an agent remove.
const NOT_BY_AGENTS: &str = "an agent may not install or remove agents";

impl Shell {
    /// A remove of `names` when it is one packaged agent: `None` for anything
    /// else, which P1's packages remove. `runs` is false for a call that
    /// would ask: an agent's remove is then typed.
    pub(crate) fn agent_remove(
        &mut self,
        id: u64,
        request: &str,
        names: &[String],
        consent: &str,
        runs: bool,
    ) -> Option<Reply> {
        let [name] = names else {
            return None;
        };
        let agent = self.roster.by_name(name).filter(|a| a.manifest().is_some());
        let agent = agent.map(|a| a.id());
        let kept = self.badges.kept.iter().any(|k| k.name == *name);
        if agent.is_none() && !kept {
            return None;
        }
        if self.acting.is_some() {
            return Some(Reply::err(NOT_BY_AGENTS));
        }
        if !runs {
            return Some(Reply::err(format!(
                "Not removed: type `remove {name}` to remove an agent"
            )));
        }
        Some(match agent {
            Some(agent) => self.remove_agent(id, request, name, agent, consent),
            None => self.remove_kept(name),
        })
    }

    /// Removes live agent `agent`, called `name`.
    fn remove_agent(
        &mut self,
        id: u64,
        request: &str,
        name: &str,
        agent: agentid::AgentId,
        consent: &str,
    ) -> Reply {
        let badge = agent.badge();
        let sha = self
            .badges
            .shas
            .iter()
            .find(|(b, _)| *b == badge)
            .map(|(_, s)| *s);
        if let Err(why) = self.revoke_agent(agent) {
            return Reply::err(format!("Not removed: the roster: {why}"));
        }
        let mut changes = self.forget_scope(name);
        let call = crate::packages::call("pkg_remove", &[String::from(name)]);
        let said = self.host.agent_pkg(&format!("agent-remove {name}"));
        let switched = match &said {
            Ok(Ok(text)) => generations(text),
            _ => None,
        };
        // A lost or late answer is settled by asking pkg once: one it no
        // longer holds was removed (r242's rule, as for an install).
        let gone = switched.is_none() && !matches!(said, Ok(Err(_))) && !self.pkg_holds(name);
        let stopped = match switched {
            Some((to, from)) => {
                let undo = sha
                    .zip(crate::undo::Name::new(name))
                    .map(|(sha, n)| Inverse::Agent {
                        name: n,
                        badge,
                        sha,
                        from: to,
                        to: from,
                        removed: true,
                    });
                changes.push(Change {
                    action: String::from("pkg_remove"),
                    owner: String::from("pkg"),
                    res: format!("agent {name} badge {badge}"),
                    before: format!("{from}"),
                    after: format!("{to}"),
                    inverse: undo,
                });
                String::new()
            }
            None if gone => {
                changes.push(Change {
                    action: String::from("pkg_remove"),
                    owner: String::from("pkg"),
                    res: format!("agent {name} badge {badge}"),
                    before: String::from("?"),
                    after: String::from("removed"),
                    inverse: None,
                });
                String::new()
            }
            None => {
                self.badges.unremoved.push(String::from(name));
                self.host
                    .audit(&format!("agents: pkg did not remove {name}: {said:?}"));
                String::from(
                    "; pkg did not remove its package yet, so it may still run until it does \
                     (Kai asks again)",
                )
            }
        };
        let memories = changes.len() - usize::from(switched.is_some() || gone);
        self.log.push(Entry {
            agent: agentid::Name::kai(),
            id,
            t_ns: self.host.now_ns(),
            form: Form::Call,
            of: None,
            tier: Some(Tier::Run),
            pack: None,
            consent: String::from(consent),
            state: State::Done,
            request: String::from(request),
            script: call,
            outcome: String::from("ran"),
            changes,
        });
        self.save_log();
        let kept = match memories {
            0 => String::new(),
            n => format!("; undo brings back its {n} memories for 10 minutes"),
        };
        Reply::ok(format!(
            "Removed agent {name}: it is stopped at the door{stopped}{kept}. undo"
        ))
    }

    /// Removes agent `name`, installed but not given its badge this start:
    /// only `pkg` and the file hold it.
    fn remove_kept(&mut self, name: &str) -> Reply {
        match self.host.agent_pkg(&format!("agent-remove {name}")) {
            Ok(Ok(_)) => {
                self.badges.kept.retain(|k| k.name != name);
                self.save_badges();
                Reply::ok(format!("Removed agent {name}."))
            }
            said => Reply::err(format!("Not removed: {said:?}")),
        }
    }

    /// Each memory of agent `name`'s scope to the trash, as a change whose
    /// undo brings it back for 10 minutes.
    fn forget_scope(&mut self, name: &str) -> Vec<Change> {
        let scope = Scope::Agent(String::from(name));
        let ids: Vec<u64> = match self.memories() {
            Ok(store) => {
                let who = Who::Agent(name);
                let theirs = store.list(who).into_iter().filter(|m| m.scope == scope);
                theirs.map(|m| m.id).collect()
            }
            Err(why) => {
                self.host
                    .audit(&format!("memory: {name}'s memories were not read: {why}"));
                Vec::new()
            }
        };
        let mut changes = Vec::new();
        for memory in ids {
            match self.trash_memory(memory) {
                Ok(trash) => changes.push(Change {
                    action: String::from("memory_forget"),
                    owner: String::from("memory"),
                    res: format!("memory {memory}"),
                    before: String::from("kept"),
                    after: String::from("forgotten"),
                    inverse: Some(Inverse::Memory {
                        id: memory,
                        how: MemoryUndo::Restore(trash.unwrap_or(0)),
                    }),
                }),
                Err(why) => self.host.audit(&format!("memory {memory}: {why}")),
            }
        }
        changes
    }

    /// The remove `pkg` did not make, asked for again.
    /// A remove pkg says it cannot make because it no longer holds the agent
    /// (an earlier answer lost) is done too.
    pub(crate) fn retry_removes(&mut self) {
        for name in core::mem::take(&mut self.badges.unremoved) {
            let done = matches!(
                self.host.agent_pkg(&format!("agent-remove {name}")),
                Ok(Ok(_))
            );
            if done || !self.pkg_holds(&name) {
                self.host.audit(&format!("agents: {name} is removed now"));
            } else {
                self.badges.unremoved.push(name);
            }
        }
    }

    /// Whether `pkg` may still hold agent `name` installed: true unless it
    /// says it does not.
    fn pkg_holds(&mut self, name: &str) -> bool {
        match self.offered_agent(name) {
            Ok(Some(offer)) => offer.installed,
            Ok(None) => false,
            Err(_) => true,
        }
    }

    /// The undo of an agent's install or remove ([`Inverse::Agent`]).
    pub(crate) fn revert_agent(&mut self, inverse: Inverse) -> Result<(String, Inverse), Refused> {
        let Inverse::Agent {
            name,
            badge,
            sha,
            from,
            to,
            removed,
        } = inverse
        else {
            return Err(Refused::Failed(String::from("not an agent's change")));
        };
        let name = name.as_str();
        if to > from {
            let line = if removed { "remove" } else { "install" };
            return Err(Refused::Kept(format!(
                "agent {name} is made again by `{line} {name}`, which is its own line"
            )));
        }
        let text = match removed {
            true => self.reinstall(name, &sha, from, to)?,
            false => self.uninstall(name, badge, from, to)?,
        };
        Ok((text, crate::undo::reverse(inverse)))
    }

    /// The undo of an install: the revoke, then `switch-back`.
    fn uninstall(&mut self, name: &str, badge: u32, from: u64, to: u64) -> Result<String, Refused> {
        let agent = self.roster.by_name(name).map(|a| a.id());
        let agent = agent.filter(|a| a.badge() == badge).ok_or_else(|| {
            Refused::Failed(format!("{name} is not on the roster as badge {badge} now"))
        })?;
        // The revoke first, so a switch that fails fails closed: the remove
        // is then asked of `pkg` until it is made.
        self.retire_agent(agent)
            .map_err(|why| Refused::Failed(format!("{why}")))?;
        Ok(match self.switch_back(to, from) {
            Ok(()) => format!("agent {name} removed"),
            Err(why) => {
                self.badges.unremoved.push(String::from(name));
                format!("agent {name} stopped at the door; its package goes when pkg can ({why})")
            }
        })
    }

    /// The undo of a remove: package `sha` again, under a new badge.
    fn reinstall(
        &mut self,
        name: &str,
        sha: &[u8; 32],
        from: u64,
        to: u64,
    ) -> Result<String, Refused> {
        let failed = |why: String| Refused::Failed(why);
        let offer = self
            .offered_agent(name)
            .map_err(failed)?
            .ok_or_else(|| failed(format!("{name} is no longer offered")))?;
        if offer.sha != *sha {
            return Err(failed(format!(
                "the image offers another package of {name} now"
            )));
        }
        self.agent_installable(name, &offer).map_err(failed)?;
        let manifest = offer.manifest.format();
        let agent = self
            .install_agent(offer.manifest, offer.sha)
            .map_err(failed)?;
        let badge = agent.badge();
        let told = self
            .host
            .agent_llm(&format!("agent-add {badge}\n{manifest}"));
        let back = match told.as_deref() {
            Ok("ok") => self.switch_back(to, from),
            _ => Err(format!("llm did not take it: {told:?}")),
        };
        if let Err(why) = back {
            let _ = self.revoke_agent(agent);
            return Err(failed(why));
        }
        let ran = self
            .host
            .agent_pkg(&format!("agent-run {name} badge={badge}"));
        let runs = match ran {
            Ok(Ok(_)) => String::new(),
            said => format!(", though it did not run yet ({said:?})"),
        };
        Ok(format!("agent {name} back as badge {badge}{runs}"))
    }

    /// `pkg`'s `switch-back <to> <from>`.
    fn switch_back(&mut self, to: u64, from: u64) -> Result<(), String> {
        match self.host.agent_pkg(&format!("switch-back {to} {from}")) {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(why)) | Err(why) => Err(format!("packages not switched back: {why}")),
        }
    }
}

/// `agent-remove`'s `generation <n> from <parent>; …`: the generation it
/// made, and its parent.
fn generations(text: &str) -> Option<(u64, u64)> {
    let words: Vec<&str> = text.split([' ', ';']).collect();
    match words.as_slice() {
        ["generation", to, "from", from, ..] => Some((to.parse().ok()?, from.parse().ok()?)),
        _ => None,
    }
}
