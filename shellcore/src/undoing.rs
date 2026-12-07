//! `undo`, `undo N` and `tune undo` over the action log (ADR 0002 D7).
//!
//! - `undo` reverts the newest live entry, its changes newest first. The undo is
//!   an entry of its own, so `undo` again redoes.
//! - An undo that stopped partway (a question, or a revert that failed) goes
//!   on at the next `undo`, and its undo entry takes in the rest.
//! - `undo N` reverts entry N, but only if no later live entry changed the same
//!   resource; otherwise it names those entries.
//! - `tune undo` is `undo` of the newest kept trial.
//! - Every inverse is compare-and-set: it runs only if the resource still reads
//!   what the change left. If it moved, the user is asked (`y` puts it back
//!   anyway). A switch the kernel refuses as too soon is tried once more.

use crate::actlog::{Change, Entry, Form, State};
use crate::undo::{self, Refused};
use crate::{Reply, Shell};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

impl Shell {
    /// `undo` with nothing (the newest live entry) or an entry number.
    pub(crate) fn undo_command(&mut self, which: &str) -> Reply {
        let which = which.trim().trim_start_matches('#');
        if which.is_empty() {
            // A send that went since the newest live entry, or a model removed
            // for good: `undo` says so, rather than taking back something older
            // the person did not mean.
            if let Some(why) = self
                .bare_send_refusal()
                .or_else(|| self.bare_unfetch_refusal())
                .or_else(|| self.bare_untrash_refusal())
                .or_else(|| self.bare_unremove_refusal())
            {
                return Reply::err(why);
            }
            // An unknown outcome since the newest live entry: it has no undo,
            // and `undo` must not reach past it to something older the person
            // did not mean (#1164's review).
            if let Some(why) = self.bare_unknown_refusal() {
                return Reply::err(why);
            }
            return match self.log.undo_target() {
                Some(id) => self.revert_entry(id, false),
                None => Reply::err("nothing to undo"),
            };
        }
        let Ok(id) = which.parse::<u64>() else {
            return Reply::err("usage: undo [entry number]");
        };
        self.undo_entry(id)
    }

    /// `undo <agent>`: the newest live entry agent `agent` made, under the
    /// same checks as `undo <id>` (a later entry on what it changed asks).
    /// Like a bare `undo`, it does not reach past an entry of that agent's
    /// whose outcome is unknown: that call may have run.
    pub(crate) fn undo_agent(&mut self, agent: &str) -> Reply {
        let own = self
            .log
            .entries()
            .rev()
            .filter(|e| e.agent.as_str() == agent);
        if let Some(why) = unknown_refusal(own) {
            return Reply::err(why);
        }
        let entries = self.log.entries().map(|e| (e.id, &e.agent, e.live()));
        match agentid::stamp::last_live(entries, agent) {
            Some(id) => self.undo_entry(id),
            None => Reply::err(format!("nothing of {agent}'s to undo")),
        }
    }

    /// What a bare `undo` says when the newest entry it would pass is an
    /// unknown outcome: what may have run, and that there is nothing to undo.
    fn bare_unknown_refusal(&self) -> Option<String> {
        unknown_refusal(self.log.entries().rev())
    }

    /// Why a bare `undo` stops: since the newest live entry, an undo removed a
    /// fetched model for good, which has nothing to redo. Going on to an older
    /// entry would undo something the person did not mean.
    fn bare_unfetch_refusal(&self) -> Option<String> {
        let removed = self
            .log
            .entries()
            .rev()
            .take_while(|e| !e.live())
            .find(|e| {
                e.of.is_some()
                    && e.changes
                        .iter()
                        .any(|c| c.action == "model_fetch" && c.inverse.is_none())
            })?;
        let model = removed
            .changes
            .iter()
            .find(|c| c.action == "model_fetch")
            .map_or("", |c| c.before.as_str());
        Some(format!(
            "Can't redo removing model {model}: fetch it again to bring it back. To undo an older entry, name it: undo <number>"
        ))
    }

    /// Why a bare `undo` stops: since the newest live entry, an undo moved a
    /// refused rules file back, which has no redo. Going on to an older entry
    /// would undo something the person did not mean.
    fn bare_untrash_refusal(&self) -> Option<String> {
        let back = self
            .log
            .entries()
            .rev()
            .take_while(|e| !e.live())
            .filter(|e| e.of.is_some())
            .find_map(|e| {
                e.changes
                    .iter()
                    .find(|c| c.action == crate::refused::REMOVE_ACTION && c.inverse.is_none())
            })?;
        let name = back.res.rsplit('/').next().unwrap_or("it");
        Some(format!(
            "Can't redo bringing {name} back: rules refused remove takes it away again, and asks. To undo an older entry, name it: undo <number>"
        ))
    }

    /// `tune undo`: the newest trial the kernel kept.
    pub(crate) fn tune_undo(&mut self) -> Reply {
        match self.log.newest_live_of(Form::Tune) {
            Some(id) => self.undo_entry(id),
            None => Reply::err("nothing to undo: no trial kept a policy"),
        }
    }

    /// Entry `id`, if it is live and nothing later changed what it changed.
    pub(crate) fn undo_entry(&mut self, id: u64) -> Reply {
        match self.log.get(id) {
            Some(entry) if entry.undoable_by_id() => {}
            Some(entry) => {
                return Reply::err(
                    self.send_refusal(entry)
                        .unwrap_or_else(|| format!("#{id} has nothing to undo")),
                );
            }
            // A held send whose entry left the log's ring is still cancelled.
            None => {
                return match self.outbox.get(id).map(|p| p.send.host.clone()) {
                    Some(host) => match self.unsend(id, &host) {
                        Ok(text) => Reply::ok(format!("Undone: {text}")),
                        Err(why) => Reply::err(why),
                    },
                    None => Reply::err(format!("no logged entry #{id}")),
                };
            }
        }
        let later = self.log.later_touching(id);
        if !later.is_empty() {
            let names: Vec<String> = later.iter().map(|n| format!("#{n}")).collect();
            return Reply::err(format!(
                "{} changed the same thing since #{id}; undo {} first",
                names.join(", "),
                match later.len() {
                    1 => "it",
                    _ => "them",
                }
            ));
        }
        self.revert_entry(id, false)
    }

    /// After an undo took a local install out: that package's network grants
    /// go, so a later package of its name starts with none (ADR 0002 D3), and
    /// pkg is asked again about every grant holder.
    pub(crate) fn local_removed(&mut self, script: &str) {
        self.grant_memo.forget_installed();
        let host = self.host.as_ref();
        let Some(package) = crate::netask::local_package(script) else {
            host.audit("network grants kept: the undone install names no package");
            return;
        };
        // An undo of an upgrade leaves the older version installed: its
        // grants stay. A pkg that cannot say is taken as the package gone.
        let why = match host.package_installed(&package) {
            Ok(true) => return,
            Ok(false) => format!("the undo took {package} out"),
            Err(pkg) => format!(
                "the undo took {package} out, as far as is known (pkg could not say: {pkg})"
            ),
        };
        if let Err(not) = self.drop_package_grants(&package, &why) {
            self.host.audit(&format!(
                "{package}'s network grants were not dropped after its undo: {not}"
            ));
        }
    }

    /// Before a local install of `package`: if pkg says it is not installed,
    /// grants left under its name (an undo that could not drop them) go, so
    /// the new package starts with none.
    pub(crate) fn fresh_package(&mut self, package: &str) {
        let host = self.host.as_ref();
        match host.package_installed(package) {
            Ok(true) => {}
            Ok(false) => {
                let why = format!("{package} was not installed before this install");
                if let Err(not) = self.drop_package_grants(package, &why) {
                    self.host.audit(&format!(
                        "{package}'s old network grants were not dropped: {not}"
                    ));
                }
            }
            Err(pkg) => host.audit(&format!(
                "{package}'s old network grants, if any, were kept: pkg could not say whether it is installed ({pkg})"
            )),
        }
    }

    /// The answer to `undo`'s question about a value that moved since.
    pub(crate) fn undo_answer(&mut self, id: u64, yes: bool) -> Reply {
        match yes {
            true => self.revert_entry(id, true),
            false => Reply::ok("Not undone; `undo` asks again"),
        }
    }

    /// Puts entry `id`'s changes back, newest first, and logs the undo as an entry
    /// whose changes put them back again.
    pub(crate) fn revert_entry(&mut self, id: u64, anyway: bool) -> Reply {
        let Some(entry) = self.log.get(id).cloned() else {
            return Reply::err("nothing to undo");
        };
        // A redo of an agent's install or remove is refused whole, before
        // any of its memories is touched (r250).
        if let Some(why) = self.agent_redo_refusal(&entry) {
            self.host.audit(&format!("undo #{id} kept: {why}"));
            return Reply::err(why);
        }
        let mut said = Vec::new();
        let mut redo: Vec<Change> = Vec::new();
        let mut left = entry.changes.clone();
        let mut stopped: Option<Reply> = None;
        // A script's file changes share one transaction (P2 task 11): the first
        // restore puts them all back, and its redo stands for each.
        let mut restored: Option<(u64, undo::Inverse)> = None;
        while let Some(change) = left.pop() {
            let Some(inverse) = change.inverse else {
                left.push(change);
                break;
            };
            if let (undo::Inverse::Fs { txn }, Some((done, again))) = (inverse, restored)
                && done == txn
            {
                redo.push(Change {
                    before: change.after.clone(),
                    after: change.before.clone(),
                    inverse: Some(again),
                    ..change
                });
                continue;
            }
            // A fetched model is removed, or its download stopped; undoing that
            // would fetch gigabytes again, so its redo has no inverse either: a
            // fresh model_fetch asks.
            if let undo::Inverse::Fetched { sha } = inverse {
                // It deletes for good, so it always asks the person first,
                // whoever asked for the undo: Kai's own `undo` call too. Only
                // a typed `y` answers (`answer_bare`).
                if !anyway {
                    self.undo_asking = Some(id);
                    self.host
                        .audit(&format!("undo #{id} asks: it removes a model for good"));
                    let mut text = undone(&said);
                    text.push_str(&format!(
                        "Remove model {} for good? No undo brings it back. y/n",
                        change.after
                    ));
                    left.push(change);
                    stopped = Some(Reply::ok(text));
                    break;
                }
                match self.model_unfetch(sha) {
                    Ok(text) => {
                        said.push(text);
                        redo.push(Change {
                            before: change.after.clone(),
                            after: change.before.clone(),
                            inverse: None,
                            ..change
                        });
                        continue;
                    }
                    Err(why) => {
                        left.push(change);
                        stopped = Some(Reply::err(format!("{}{why}", undone(&said))));
                        break;
                    }
                }
            }
            // A refused rules file comes back from the trash; its redo has no
            // inverse, since only the person's `rules refused remove`, which
            // asks, takes one away.
            if let undo::Inverse::Refused { n } = inverse {
                match self.refused_untrash(n) {
                    Ok(text) => {
                        said.push(text);
                        redo.push(Change {
                            before: change.after.clone(),
                            after: change.before.clone(),
                            inverse: None,
                            ..change
                        });
                        continue;
                    }
                    Err(Refused::Kept(why)) => {
                        self.host.audit(&format!("undo #{id} kept: {why}"));
                        left.push(change);
                        stopped = Some(Reply::err(format!("{}{why}", undone(&said))));
                        break;
                    }
                    Err(Refused::Failed(why) | Refused::Moved(why)) => {
                        self.host.audit(&format!("undo #{id} failed: {why}"));
                        left.push(change);
                        stopped = Some(Reply::err(format!(
                            "{}{why}; try undo again",
                            undone(&said)
                        )));
                        break;
                    }
                }
            }
            // A held send is cancelled; undoing that never sends it, so its
            // redo has no inverse: a send always asks again.
            if let undo::Inverse::Unsend { entry: held } = inverse {
                match self.unsend(held, &change.res) {
                    Ok(text) => {
                        said.push(text);
                        redo.push(Change {
                            before: change.after.clone(),
                            after: String::from(crate::outbox::Stage::Cancelled.word()),
                            inverse: None,
                            ..change
                        });
                        continue;
                    }
                    Err(why) => {
                        left.push(change);
                        stopped = Some(Reply::err(format!("{}{why}", undone(&said))));
                        break;
                    }
                }
            }
            // An install undone takes the agent's memories for good: the
            // person says so first, as for a model (r250).
            // At the typed `y` it counts again, and asks again if the count
            // grew since (r251).
            if let Some((question, count)) = self.uninstall_asks(inverse)
                && (!anyway
                    || self
                        .uninstall_asked
                        .is_some_and(|(e, n)| e != id || count > n))
            {
                self.uninstall_asked = Some((id, count));
                self.undo_asking = Some(id);
                self.host.audit(&format!(
                    "undo #{id} asks: it removes an agent's memories for good"
                ));
                let mut text = undone(&said);
                text.push_str(&question);
                left.push(change);
                stopped = Some(Reply::ok(text));
                break;
            }
            let reverted = match inverse {
                undo::Inverse::Generation { from, to } => self
                    .switch_generation(from, to, anyway)
                    .map(|text| (text, undo::reverse(inverse))),
                undo::Inverse::Instruction { id: rule, made } => self
                    .revert_instruction(rule, made)
                    .map(|text| (text, undo::reverse(inverse)))
                    .map_err(Refused::Failed),
                undo::Inverse::Keep { app, on } => self
                    .revert_keep(app.as_str(), on)
                    .map(|text| (text, undo::reverse(inverse)))
                    .map_err(Refused::Failed),
                undo::Inverse::MemoryProposals { on } => {
                    let text = self.revert_memory_proposals(on);
                    Ok((text, undo::reverse(inverse)))
                }
                undo::Inverse::Goal { id: goal, paused } => self
                    .revert_goal(goal, paused)
                    .map(|text| (text, undo::reverse(inverse)))
                    .map_err(Refused::Failed),
                undo::Inverse::Memory { id: memory, how } => self
                    .revert_memory(memory, how)
                    .map(|(text, redo)| {
                        (
                            text,
                            undo::Inverse::Memory {
                                id: memory,
                                how: redo,
                            },
                        )
                    })
                    .map_err(Refused::Failed),
                undo::Inverse::Agent { .. } => self.revert_agent(inverse),
                undo::Inverse::Quota { agent, tokens } => {
                    self.revert_quota(agent.as_str(), tokens, &change.after, anyway)
                }
                undo::Inverse::Profile { key } => self
                    .revert_profile(key)
                    .map(|(text, redo)| (text, undo::Inverse::Profile { key: redo }))
                    .map_err(Refused::Failed),
                undo::Inverse::NetGrant { id: grant, held } => self
                    .revert_net_grant(grant, held, &change.res)
                    .map(|text| (text, undo::reverse(inverse)))
                    .map_err(Refused::Failed),
                undo::Inverse::Model { back, from } => self
                    .model_back(back, from, anyway)
                    .map(|text| (text, undo::reverse(inverse))),
                undo::Inverse::Local { from, to } if to < from => {
                    let ids = undo::Ids {
                        made: id,
                        next: self.next_id,
                    };
                    let done = undo::revert(self.host.as_ref(), inverse, anyway, ids);
                    if done.is_ok() {
                        self.local_removed(&entry.script);
                    }
                    done
                }
                other => {
                    let ids = undo::Ids {
                        made: id,
                        next: self.next_id,
                    };
                    undo::revert(self.host.as_ref(), other, anyway, ids)
                }
            };
            match reverted {
                Ok((text, again)) => {
                    if let undo::Inverse::Fs { txn } = inverse {
                        restored = Some((txn, again));
                    }
                    said.push(text);
                    redo.push(Change {
                        before: change.after.clone(),
                        after: change.before.clone(),
                        inverse: Some(again),
                        ..change
                    });
                }
                Err(Refused::Moved(now)) => {
                    self.undo_asking = Some(id);
                    self.host
                        .audit(&format!("undo #{id} asks: changed since (now {now})"));
                    let mut text = undone(&said);
                    text.push_str(&format!(
                        "The {} changed since (now {now}); put {} back anyway? y/n",
                        change.res,
                        undo::target(inverse)
                    ));
                    left.push(change);
                    stopped = Some(Reply::ok(text));
                    break;
                }
                Err(Refused::Failed(why)) => {
                    self.host.audit(&format!("undo #{id} failed: {why}"));
                    left.push(change);
                    stopped = Some(Reply::err(format!(
                        "{}{why}; try undo again",
                        undone(&said)
                    )));
                    break;
                }
                // Nothing was put back, and asking again would find the same.
                Err(Refused::Kept(why)) => {
                    self.host.audit(&format!("undo #{id} kept: {why}"));
                    left.push(change);
                    stopped = Some(Reply::err(format!("{}{why}", undone(&said))));
                    break;
                }
            }
        }
        if !redo.is_empty() {
            self.log_undo(&entry, left, redo);
        }
        stopped.unwrap_or_else(|| Reply::ok(format!("Undone: {}", said.join("; "))))
    }

    /// The undo of `entry` as an entry: what it put back, and what of `entry` is
    /// still to undo.
    fn log_undo(&mut self, entry: &Entry, left: Vec<Change>, redo: Vec<Change>) {
        // The undo an earlier `undo` of `entry` left partway, when it is the
        // newest live entry: this one goes on with it (bug-hunt-3 H3-22). Only
        // when all it put back can be put back again: a change with no inverse
        // would make the joined undo entry not live, and its first half's redo
        // would be lost, so that undo is an entry of its own, as before.
        let redoable = redo.iter().all(|c| c.inverse.is_some_and(|i| i.is_read()));
        let earlier = self
            .log
            .newest_live()
            .filter(|_| redoable)
            .filter(|&u| self.log.get(u).is_some_and(|e| e.of == Some(entry.id)));
        if let Some(original) = self.log.get_mut(entry.id) {
            original.changes = left;
            if original.changes.is_empty() {
                original.state = State::Undone;
            }
        }
        if let Some(earlier) = earlier {
            self.host
                .audit(&format!("undo #{earlier}: undid more of #{}", entry.id));
            if let Some(undo) = self.log.get_mut(earlier) {
                undo.changes.extend(redo);
            }
            return;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.host.audit(&format!("undo #{id}: undid #{}", entry.id));
        self.log.push(Entry {
            agent: agentid::Name::kai(),
            id,
            t_ns: self.host.now_ns(),
            form: Form::Undo,
            of: Some(entry.id),
            tier: None,
            pack: None,
            consent: String::from("typed"),
            state: State::Done,
            request: String::from("undo"),
            script: String::new(),
            outcome: String::from("done"),
            changes: redo,
        });
    }

    /// Logs a trial the kernel kept, if one was, so `undo` can put it back.
    pub(crate) fn log_kept_trial(&mut self) {
        let Some(kept) = self.tuner.take_kept() else {
            return;
        };
        let (before, after) = (kept.before, kept.after);
        let change = Change {
            action: String::from("tune"),
            owner: String::from("kernel"),
            res: String::from("policy"),
            before: undo::spec_name(before.0, before.1),
            after: undo::spec_name(after.0, after.1),
            inverse: Some(undo::Inverse::Spec {
                policy: before.0,
                preset: before.1,
                after,
            }),
        };
        self.log.push(Entry {
            agent: agentid::Name::kai(),
            id: kept.id,
            t_ns: self.host.now_ns(),
            form: Form::Tune,
            of: None,
            tier: None,
            pack: None,
            consent: String::from("yes"),
            state: State::Done,
            request: format!("tune {}", kept.target),
            script: String::new(),
            outcome: format!("kept {}", change.after),
            changes: alloc::vec![change],
        });
    }
}

/// `Undone: …` and a newline when something was put back before a stop.
fn undone(said: &[String]) -> String {
    match said.is_empty() {
        true => String::new(),
        false => format!("Undone: {}\n", said.join("; ")),
    }
}

/// What an undo says when, among `newest_first` down to the newest live one,
/// an entry's outcome is unknown: what may have run, and that there is
/// nothing to undo.
fn unknown_refusal<'a>(
    newest_first: impl Iterator<Item = &'a crate::actlog::Entry>,
) -> Option<String> {
    let entry = newest_first
        .take_while(|e| !e.live())
        .find(|e| e.state == crate::actlog::State::Unknown)?;
    let row = entry
        .outcome
        .rsplit_once("; ")
        .and_then(|(_, tail)| tail.strip_suffix(" may have run"))
        .unwrap_or("a call");
    Some(format!(
        "the outcome of {row} is not known, so there is nothing to undo; check it"
    ))
}
