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

use crate::actions::Pending;
use crate::actlog::{Change, Entry, Form, State};
use crate::tiers::Tier;
use crate::undo::{Inverse, MemoryUndo, Refused};
use crate::{Reply, Shell};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use kaimem::record::Scope;

/// What the card asks before a remove from the panel removes an agent.
const REMOVE_WHY: &str = "a remove from Start or the pane is asked on the card";

/// Why an agent's step is refused an agent remove.
const NOT_BY_AGENTS: &str = "an agent may not install or remove agents";

impl Shell {
    /// A remove of `names` when it is one packaged agent: `None` for anything
    /// else, which may be an app Kai built (`appinstall`). `runs` is false for a call that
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
        // From the panel (Start's row, the pane) it asks on the card first:
        // one press never removes an agent (r265).
        if self.in_panel
            && let Some(agent) = agent
        {
            return Some(self.ask_agent_remove(id, request, name, agent.badge()));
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
        // A remove the panel asked about and this one is not: its card's
        // answer, when it comes, runs nothing and says so (r265).
        if let Some((asked, _)) = self.remove_asked.take_if(|(_, n)| n == name)
            && asked != id
        {
            self.retired_card = Some(asked);
        }
        // A memory of its scope from before now never comes back into a
        // later agent of its name; only this remove's own undo, of the same
        // package, lifts that (`reinstall`) (r250).
        self.note_retired(name);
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
                // No undo: its memories never come back without it (r250).
                changes.push(Change {
                    action: String::from("pkg_remove"),
                    owner: String::from("pkg"),
                    res: format!("agent {name} badge {badge}"),
                    before: String::from("installed"),
                    after: String::from("stopped at the door"),
                    inverse: None,
                });
                self.badges.unremoved.push(String::from(name));
                self.host
                    .audit(&format!("agents: pkg did not remove {name}: {said:?}"));
                String::from(
                    "; pkg did not remove its package yet, so it may still run until it does \
                     (Kai asks again)",
                )
            }
        };
        let memories = changes.len() - 1;
        let undoable = changes
            .iter()
            .any(|c| matches!(c.inverse, Some(Inverse::Agent { .. })));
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
        self.save_log_marking(id);
        let kept = match (memories, undoable) {
            (0, _) => String::new(),
            (n, true) => format!("; undo brings back its {n} memories for 10 minutes"),
            (n, false) => format!("; its {n} memories go for good in 10 minutes"),
        };
        // Only an entry `undo` reaches says so (r251).
        let again = match undoable {
            true => String::from(". undo"),
            false => format!("; `install {name}` brings it back"),
        };
        Reply::ok(format!(
            "Removed agent {name}: it is stopped at the door{stopped}{kept}{again}"
        ))
    }

    /// Why a bare `undo` stops: since the newest live entry, an agent was
    /// removed with no undo. Going on to an older entry would undo
    /// something the person did not mean (r251).
    pub(crate) fn bare_unremove_refusal(&self) -> Option<String> {
        let removed = self
            .log
            .entries()
            .rev()
            .take_while(|e| !e.live())
            .find_map(|e| {
                e.changes.iter().find(|c| {
                    c.action == "pkg_remove" && c.inverse.is_none() && c.res.starts_with("agent ")
                })
            })?;
        let name = removed.res.split(' ').nth(1).unwrap_or("it");
        Some(format!(
            "Can't undo removing agent {name}: `install {name}` brings it back. To undo an older entry, name it: undo <number>"
        ))
    }

    /// Removes agent `name`, installed but not given its badge this start:
    /// only `pkg` and the file hold it.
    /// Its memories go for good, as an agent the start finds unknown does:
    /// it was never restored, so nothing of its could be undone (r250).
    fn remove_kept(&mut self, name: &str) -> Reply {
        let said = self.host.agent_pkg(&format!("agent-remove {name}"));
        // A lost answer, or a refusal, is settled by asking pkg once: one
        // it no longer holds is removed (r242's rule).
        if !matches!(said, Ok(Ok(_))) && self.pkg_holds(name) {
            return Reply::err(format!("Not removed: {said:?}"));
        }
        let badges: Vec<u32> = self
            .badges
            .kept
            .iter()
            .filter(|k| k.name == name)
            .map(|k| k.badge)
            .collect();
        self.badges.kept.retain(|k| k.name != name);
        self.save_badges();
        // `keep_unsettled` left the badge live in llm: retire it there.
        self.badges.untold.extend(badges.iter().copied());
        self.tell_retired();
        self.trash_agents_memories(name);
        self.host.audit(&format!(
            "agents: kept agent {name} (badge {badges:?}) removed, with its memories"
        ));
        Reply::ok(format!("Removed agent {name}, with its memories."))
    }

    /// Each memory of agent `name`'s scope to the trash, as a change whose
    /// undo brings it back for 10 minutes.
    fn forget_scope(&mut self, name: &str) -> Vec<Change> {
        let ids = match self.scope_ids(name) {
            Ok(ids) => ids,
            Err(why) => {
                self.host
                    .audit(&format!("memory: {name}'s memories were not read: {why}"));
                self.notices.push(format!(
                    "{name}'s memories could not be read, so they stay; Settings shows them"
                ));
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

    /// The memories of agent `name`'s scope, by id, from the volume's own
    /// files, as `trash_agents_memories` finds them: a file the store left
    /// out or doubled is among them (r250).
    pub(crate) fn scope_ids(&self, name: &str) -> Result<Vec<u64>, String> {
        let scope = Scope::Agent(String::from(name));
        let mut ids = alloc::collections::BTreeSet::new();
        for (file, text) in self.host.memory_files()? {
            let Some((id, _)) = crate::memstore::file_id(&file) else {
                continue;
            };
            let read = kaimem::record::decode(&text);
            if read.is_ok_and(|read| read.memories.iter().any(|m| m.scope == scope)) {
                ids.insert(id);
            }
        }
        Ok(ids.into_iter().collect())
    }

    /// The remove `pkg` did not make, asked for again.
    /// A remove pkg says it cannot make because it no longer holds the agent
    /// (an earlier answer lost) is done too.
    pub(crate) fn retry_removes(&mut self) {
        for name in core::mem::take(&mut self.badges.unremoved) {
            // Installed again since, with the person's consent: that install
            // is not the old remove's to take away (r250).
            if self.roster.by_name(&name).is_some() {
                self.host.audit(&format!(
                    "agents: {name} is installed again; its old remove ends"
                ));
                continue;
            }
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
        if let Some(why) = redo_refusal(&inverse) {
            return Err(Refused::Kept(why));
        }
        let text = match removed {
            true => self.reinstall(name, &sha, from, to)?,
            false => self.uninstall(name, badge, from, to)?,
        };
        Ok((text, crate::undo::reverse(inverse)))
    }

    /// Why `entry` may not be undone at all: it redoes an agent's install
    /// or remove, which is a line of its own. Checked before any of its
    /// changes is put back, so its memories stay as they are (r250).
    pub(crate) fn agent_redo_refusal(&self, entry: &Entry) -> Option<String> {
        entry
            .changes
            .iter()
            .find_map(|c| c.inverse.as_ref().and_then(redo_refusal))
    }

    /// Why Kai's own `undo` may not revert `entry`: it would bring a removed
    /// agent back, with every action of its manifest and no card; or undo
    /// an install whose agent holds memories, which go for good (r250).
    pub(crate) fn agent_undo_refusal(&self, entry: &Entry) -> Option<String> {
        let (name, removed) = entry.changes.iter().find_map(|c| match c.inverse {
            Some(Inverse::Agent {
                name,
                removed,
                from,
                to,
                ..
            }) if to < from => Some((name, removed)),
            _ => None,
        })?;
        let name = name.as_str();
        let id = entry.id;
        if removed {
            return Some(format!(
                "#{id} would bring agent {name} back, which only you may undo: type `undo`, or `install {name}`"
            ));
        }
        let held = self.agent_memories(name).map_or(true, |n| n > 0);
        held.then(|| {
            format!(
                "#{id} would remove agent {name} and its memories for good, which only you may undo: type `undo`"
            )
        })
    }

    /// The question an undo of agent `name`'s install asks first, when its
    /// memories would go for good with it, as an undo that removes a model
    /// does: `None` when it holds none (r250).
    /// With the question, the count it asked about (`usize::MAX` when they
    /// could not be counted).
    pub(crate) fn uninstall_asks(&self, inverse: Inverse) -> Option<(String, usize)> {
        let Inverse::Agent {
            name,
            badge,
            removed: false,
            from,
            to,
            ..
        } = inverse
        else {
            return None;
        };
        let name = name.as_str();
        // An undo that will fail asks nothing first (r251).
        let held = self
            .roster
            .by_name(name)
            .is_some_and(|a| a.id().badge() == badge);
        if to > from || !held {
            return None;
        }
        let (what, count) = match self.agent_memories(name) {
            Ok(0) => return None,
            Ok(n) => (format!("its {n} memories go"), n),
            Err(_) => (
                String::from("its memories (they could not be counted) go"),
                usize::MAX,
            ),
        };
        Some((
            format!(
                "Undo installing agent {name}? It stops, and {what} for good: no undo brings them back. y/n"
            ),
            count,
        ))
    }

    /// How many memories agent `name`'s retire takes for good: its scope's
    /// live ones, and the trashed ones its own forgets could bring back,
    /// which `trash_agents_memories` drops too (r251).
    fn agent_memories(&self, name: &str) -> Result<usize, String> {
        let mut ids: alloc::collections::BTreeSet<u64> =
            self.scope_ids(name)?.into_iter().collect();
        let own: alloc::collections::BTreeSet<u64> = self
            .log
            .entries()
            .filter(|e| e.agent.as_str() == name)
            .flat_map(|e| e.changes.iter())
            .filter_map(|c| match c.inverse {
                Some(Inverse::Memory { id, .. }) => Some(id),
                _ => None,
            })
            .collect();
        for item in self.host.memory_trash_list()? {
            if let Some((id, _)) = crate::memstore::file_id(&item.name)
                && own.contains(&id)
            {
                ids.insert(id);
            }
        }
        Ok(ids.len())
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
        // The package the remove left in the store, else an offer of it.
        let offer = self
            .offered_agent_at(name, sha)
            .map_err(failed)?
            .ok_or_else(|| Refused::Kept(format!("{name} is no longer offered")))?;
        // Asking again finds the same: kept, not failed.
        if offer.sha != *sha {
            return Err(Refused::Kept(format!(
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
        if told.as_deref() != Ok("ok") {
            let _ = self.revoke_agent(agent);
            return Err(failed(format!("llm did not take it: {told:?}")));
        }
        match self.host.agent_pkg(&format!("switch-back {to} {from}")) {
            Ok(Ok(_)) => {}
            Ok(Err(why)) => {
                let _ = self.revoke_agent(agent);
                return Err(failed(format!("packages not switched back: {why}")));
            }
            // A lost answer is settled by asking pkg once, so the roster and
            // pkg never disagree for want of it (r242's rule; r250).
            Err(lost) => match self.offered_agent(name) {
                Ok(Some(now)) if now.installed && now.sha == *sha => {}
                Ok(Some(now)) if now.installed => {
                    self.keep_unsettled(agent, *sha);
                    return Err(Refused::Kept(format!(
                        "pkg holds another package of {name} now; it is settled at the next start"
                    )));
                }
                Ok(_) => {
                    let _ = self.revoke_agent(agent);
                    return Err(failed(format!("packages not switched back: {lost}")));
                }
                Err(why) => {
                    self.keep_unsettled(agent, *sha);
                    return Err(Refused::Kept(format!(
                        "pkg did not answer ({lost}; {why}); {name} is settled at the next start"
                    )));
                }
            },
        }
        // The same package is back: its memories may come back with it.
        self.lift_retired(name);
        let ran = self
            .host
            .agent_pkg(&format!("agent-run {name} badge={badge}"));
        let runs = match ran {
            Ok(Ok(_)) => String::new(),
            said => format!(", though it did not run yet ({said:?})"),
        };
        Ok(format!("agent {name} back as badge {badge}{runs}"))
    }

    /// A remove of agent `name`, badge `badge`, from the panel: asked on the
    /// card, Allow or Deny, and nothing changes yet (r265).
    fn ask_agent_remove(&mut self, id: u64, request: &str, name: &str, badge: u32) -> Reply {
        let call = crate::packages::call("pkg_remove", &[String::from(name)]);
        self.host
            .audit(&format!("request {id}: {call} asks (agent, badge {badge})"));
        let asked = crate::goalrows::Asked {
            call: &call,
            note: format!(
                "agent {name}, badge {badge}: it stops, and its actions, asks and memories go"
            ),
            question: format!("{call}? It stops, and what it was allowed goes with it."),
            why: REMOVE_WHY,
        };
        let name = String::from(name);
        self.remove_asked = Some((id, name.clone()));
        let waiting = crate::goalrows::Waiting::RemoveAgent { name, badge };
        self.card_ask(id, request, asked, |pending| pending.goal = Some(waiting))
    }

    /// The remove a card's Allow was for (`goalrows::answer_goal`, after its
    /// ONCE checked): agent `name`, if it is still on the roster as `badge`.
    /// Otherwise nothing changes, and the reply says why.
    pub(crate) fn agent_remove_allowed(
        &mut self,
        pending: &Pending,
        name: &str,
        badge: u32,
    ) -> Reply {
        let agent = self.roster.by_name(name).map(|a| a.id());
        let Some(agent) = agent.filter(|a| a.badge() == badge) else {
            let why = format!("{name} is no longer installed as the agent you were asked about");
            self.record(pending.id, &pending.request, &pending.checked.script, &why);
            return Reply::err(format!("Not removed: {why}. Nothing changed."));
        };
        self.remove_agent(pending.id, &pending.request, name, agent, "yes")
    }

    /// `pkg`'s `switch-back <to> <from>`.
    fn switch_back(&mut self, to: u64, from: u64) -> Result<(), String> {
        match self.host.agent_pkg(&format!("switch-back {to} {from}")) {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(why)) | Err(why) => Err(format!("packages not switched back: {why}")),
        }
    }
}

/// Why `inverse` may not be put back: it redoes an agent's install or
/// remove, which is a line of its own (`install` asks).
fn redo_refusal(inverse: &Inverse) -> Option<String> {
    let Inverse::Agent {
        name,
        from,
        to,
        removed,
        ..
    } = inverse
    else {
        return None;
    };
    let line = if *removed { "remove" } else { "install" };
    let name = name.as_str();
    (to > from).then(|| {
        format!(
            "agent {name} is made again by `{line} {name}`, which is its own line. To undo an older entry, name it: undo <number>"
        )
    })
}

/// `agent-remove`'s and `app-remove`'s `generation <n> from <parent>; …`: the generation it
/// made, and its parent.
pub(crate) fn generations(text: &str) -> Option<(u64, u64)> {
    let words: Vec<&str> = text.split([' ', ';']).collect();
    match words.as_slice() {
        ["generation", to, "from", from, ..] => Some((to.parse().ok()?, from.parse().ok()?)),
        _ => None,
    }
}
