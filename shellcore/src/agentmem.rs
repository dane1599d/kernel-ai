//! An agent's own memories (ADR 0013 §3 and §6; row P3): a packaged agent
//! whose manifest has a `memory` line reaches the memory rows, in its own
//! scope only. Everyone else's step stays [`PERSON_ONLY`]: a built-in, and a
//! packaged agent with `memory none`.
//!
//! - **Two gates.** The row must be on the manifest's `actions` line, which
//!   the one door holds before tiers (`agentid::Roster::admit`), and the
//!   `memory` line must grant it: `memory read` for `memory_list` and
//!   `memory_search`, `memory write` for `memory_remember`, `memory_edit`
//!   and `memory_forget`. `memory_forget_all` is the person's alone.
//! - **Its own scope only.** It keeps a memory as `scope=<its name>`
//!   (`kaimem::store::Who::Agent`), reads only those, and edits or forgets
//!   only those: a memory of the person's (`all`) or another agent's is
//!   answered as no memory at all, so its id says nothing.
//! - **kaimem's rules, unchanged.** A remember goes through
//!   `kaimem::remember::decide` as `Asker::Agent`: a directive
//!   (`kaimem::directive`) is refused, whoever writes it, and an edit is held
//!   to the same. An agent's step is never steered by a read today, so its
//!   words are Literal: the Content refusal is here for when an agent's
//!   arguments carry a read's label, and whatever an agent keeps stays in its
//!   own scope, which never reaches the person's prompt.
//! - **Room for the person.** The store holds each agent to its own cap and
//!   all agents together to half of it (`kaimem::store::MAX_PER_AGENT`,
//!   `MAX_FOR_AGENTS`), on a remember and on an undo or redo that brings one
//!   back: the person always has at least 256 places; above that, free room
//!   is open to agents until they hold 256 together.
//! - **Retired, forgotten.** Retiring an agent removes its scope for good: its
//!   live files and their trashed versions are dropped, no entry's undo brings
//!   one back, and a file of a removed agent's scope never comes back
//!   (`restore_check`): a later package under its name starts with none.
//! - **The person's conversation** is emptied only for a change to the
//!   person's own memories: an agent's forget or edit leaves it be.
//! - **Never the person's words.** The person's prompt carries scope `all`
//!   only (`kaimem::prompt`), so an agent's notes never stand in for what the
//!   user said. Entries name the agent and the memory's number, never its
//!   words; forget, the trash, undo (`undo <agent>`) and the purge are M2's.
//! - **No card.** The manifest's `memory` line is what the person approved
//!   for it, at install (P4's ask): these run without asking, within it, and
//!   its replies offer no undo, which is the person's (`undo <agent>`).
//! - **Ids are shared.** A memory's id is the store's next, so the ids an
//!   agent sees tell it roughly how many memories were made in all; never
//!   what they are.

use crate::Reply;
use crate::Shell;
use crate::memrows::{PERSON_ONLY, ran};
use agentabi::consent::{Decision, Label, Why};
use agentid::Caller;
use alloc::format;
use alloc::string::{String, ToString};
use kaimem::record::Scope;
use kaimem::remember::{Asker, Verdict};
use kaimem::store::Who;

/// The `memory` volume's file of agents retired in the last 10 minutes: one
/// `<name> <wall ns>` a line, no memory's words.
pub const RETIRED: &str = "retired";
const RETIRED_HEADER: &str = "kai-memory-retired 1";

/// What an agent is told of a memory it may not see: the same as for one
/// that does not exist.
fn no_memory(memory: u64) -> String {
    format!("no memory {memory}; memory_list shows them")
}

/// A reply's words as an agent is told them: the undo is the person's.
fn for_agent(mut reply: Reply) -> Reply {
    reply.text = reply
        .text
        .replace("). undo", ").")
        .replace(" changed. undo", " changed.")
        .replace("unless you undo", "unless the person undoes it");
    reply
}

impl Shell {
    /// A memory row of the step `caller` runs, with its tier decided.
    pub(crate) fn agent_memory_call(
        &mut self,
        id: u64,
        caller: &Caller,
        row: &str,
        values: &[(&'static str, String)],
        decision: Decision,
    ) -> Reply {
        let grant = self
            .roster
            .get(caller.id())
            .and_then(|agent| agent.manifest())
            .map(|manifest| manifest.memory)
            .filter(|memory| memory.read || memory.write);
        let Some(grant) = grant else {
            return Reply::err(PERSON_ONLY);
        };
        let name = caller.name().as_str().to_string();
        let value = |arg: &str| {
            values
                .iter()
                .find(|(n, _)| *n == arg)
                .map(|(_, v)| v.as_str())
        };
        let memory = value("id").and_then(|v| v.parse::<u64>().ok());
        let label = match decision.why {
            Why::Steered(source) => Label::Content(source),
            _ => Label::Literal,
        };
        let reply = match row {
            "memory_list" | "memory_search" if !grant.read => {
                Reply::err(format!("{name} may not read memories"))
            }
            "memory_list" => self.memory_list_as(id, None, Some(&name)),
            "memory_search" => {
                self.memory_list_as(id, Some(value("query").unwrap_or("")), Some(&name))
            }
            "memory_remember" => {
                let asker = Asker::Agent {
                    name: &name,
                    may_write: grant.write,
                    text: value("text").unwrap_or_default(),
                    label,
                };
                match kaimem::remember::decide(asker, false) {
                    Verdict::Runs { text, scope } => self.memory_kept_in(id, &text, scope, ran()),
                    Verdict::Refused(why) => Reply::err(format!("Not remembered: {why}")),
                    // An agent's own memory never asks (`decide`).
                    Verdict::Asks { .. } => {
                        Reply::err("Not remembered: an agent's memory never asks")
                    }
                }
            }
            "memory_edit" | "memory_forget" if !grant.write => {
                Reply::err(format!("{name} may not write memories"))
            }
            "memory_edit" | "memory_forget" => {
                let Some(memory) = memory else {
                    return Reply::err(format!("{row} needs its id"));
                };
                if !self.agents_own(&name, memory) {
                    return Reply::err(no_memory(memory));
                }
                match row {
                    "memory_forget" => self.memories_forgotten(id, &[memory], ran()),
                    _ => self.agent_memory_edit(id, &name, memory, value("text"), label),
                }
            }
            _ => Reply::err(PERSON_ONLY),
        };
        // A list's words are the memories': they are shown as kept.
        match row {
            "memory_list" | "memory_search" => reply,
            _ => for_agent(reply),
        }
    }

    /// Removes every memory of retired agent `name`'s scope for good: each
    /// live file of the scope on the volume, those the store left out too,
    /// and every trashed version of a memory it held, dropped from the trash
    /// at once; and no log entry keeps an undo that would bring one back. A
    /// later agent under its name finds none. What could not go is audited
    /// and told to the person.
    pub(crate) fn trash_agents_memories(&mut self, name: &str) {
        let scope = Scope::Agent(name.to_string());
        let mut left = 0;
        // The volume's own files, not the store's: a doubled or left-out one
        // in the scope goes too.
        let files = self.host.memory_files().unwrap_or_else(|why| {
            self.host.audit(&format!(
                "memory: {name}'s memories could not be read: {why}"
            ));
            left += 1;
            alloc::vec::Vec::new()
        });
        let mut ids: alloc::collections::BTreeSet<u64> = alloc::collections::BTreeSet::new();
        let mut names = alloc::vec::Vec::new();
        for (file, text) in &files {
            let Some((id, _)) = crate::memstore::file_id(file) else {
                continue;
            };
            let read = kaimem::record::decode(text);
            if read.is_ok_and(|read| read.memories.iter().any(|m| m.scope == scope)) {
                ids.insert(id);
                names.push(file.clone());
            }
        }
        // Every memory its own entries changed was its own scope's.
        for entry in self.log.entries().filter(|e| e.agent.as_str() == name) {
            for change in &entry.changes {
                if let Some(crate::undo::Inverse::Memory { id, .. }) = change.inverse {
                    ids.insert(id);
                }
            }
        }
        if !names.is_empty() {
            let ops: alloc::vec::Vec<crate::host::MemoryOp<'_>> = names
                .iter()
                .map(|n| crate::host::MemoryOp::Trash(n))
                .collect();
            if let Err(why) = self.host.memory_change(&ops, &mut |_| Ok(())) {
                self.host
                    .audit(&format!("memory: {name}'s memories stayed: {why}"));
                left += names.len();
            }
            self.memory_book.store = None;
        }
        // Their trashed versions go at once: nothing brings one back.
        let trashed = self.host.memory_trash_list().unwrap_or_else(|why| {
            self.host.audit(&format!(
                "memory: {name}'s trashed memories could not be listed: {why}"
            ));
            left += 1;
            alloc::vec::Vec::new()
        });
        for item in trashed {
            let Some((id, _)) = crate::memstore::file_id(&item.name) else {
                continue;
            };
            if ids.contains(&id)
                && let Err(why) = self.host.memory_drop(item.trash)
            {
                self.host.audit(&format!(
                    "memory: {} of {name} was not dropped: {why}",
                    item.name
                ));
                left += 1;
            }
        }
        // No entry, the agent's or the person's, undoes into the scope again.
        // A person's entry that changed others too (a forget-all) keeps its
        // own part, undoable as before; the agent's part is taken out.
        let theirs = |c: &crate::actlog::Change| matches!(c.inverse, Some(crate::undo::Inverse::Memory { id, .. }) if ids.contains(&id));
        let touched: alloc::vec::Vec<u64> = self
            .log
            .entries()
            .filter(|e| e.changes.iter().any(theirs))
            .map(|e| e.id)
            .collect();
        let cleared = !touched.is_empty();
        for at in touched {
            if let Some(entry) = self.log.get_mut(at) {
                let mixed = entry.agent.as_str() != name && !entry.changes.iter().all(theirs);
                match mixed {
                    true => entry.changes.retain(|c| !theirs(c)),
                    false => entry
                        .changes
                        .iter_mut()
                        .filter(|c| theirs(c))
                        .for_each(|c| c.inverse = None),
                }
            }
        }
        self.save_log();
        // A memory of its scope from before now never comes back, though a
        // later agent is installed under its name: kept on the volume, for as
        // long as the trash can hold one (`restore_check`).
        self.note_retired(name);
        if cleared {
            self.notices.push(format!(
                "{name}'s memory changes can no longer be undone; undo now reaches the entry before them"
            ));
        }
        if left > 0 {
            self.notices.push(format!(
                "{left} of {name}'s memories could not be removed with it; Settings shows them"
            ));
        }
    }

    /// Adds retired agent `name`, as of now, to the volume's [`RETIRED`] file,
    /// whose entries older than the trash's 10 minutes are let go.
    pub(crate) fn note_retired(&mut self, name: &str) {
        self.write_retired(name, true);
    }

    /// Takes `name` off the [`RETIRED`] file: the undo of its remove brought
    /// the same package back, so its memories may come back with it (r250).
    pub(crate) fn lift_retired(&mut self, name: &str) {
        self.write_retired(name, false);
    }

    /// The [`RETIRED`] file with a record of `name` added as of now, or its
    /// newest record taken off: an older retire of the name still holds
    /// its memories back (r251). Nothing is written when the file cannot be
    /// read, which would lose every other record.
    fn write_retired(&mut self, name: &str, add: bool) {
        let now = self.host.wall_ns();
        let mut retired = match self.retired() {
            Ok(retired) => retired,
            Err(why) => {
                self.host
                    .audit(&format!("memory: the retired agents were not read: {why}"));
                self.notices.push(format!(
                    "{name}'s retired mark could not be changed: the memory volume could not be read"
                ));
                return;
            }
        };
        retired.retain(|(_, at)| now.saturating_sub(*at) < kaimem::store::FORGET_UNDO_NS);
        match add {
            true => retired.push((String::from(name), now)),
            false => {
                let newest = (0..retired.len())
                    .filter(|&i| retired[i].0 == name)
                    .max_by_key(|&i| retired[i].1);
                if let Some(at) = newest {
                    retired.remove(at);
                }
            }
        }
        let mut text = format!("{RETIRED_HEADER}\n");
        for (n, at) in &retired {
            text.push_str(&format!("{n} {at}\n"));
        }
        let ops = [crate::host::MemoryOp::Put {
            name: RETIRED,
            text: &text,
        }];
        match self.host.memory_change(&ops, &mut |_| Ok(())) {
            Err(why) if add => {
                self.host
                    .audit(&format!("memory: {name} not kept as retired: {why}"));
                self.notices.push(format!(
                    "{name}'s memories in the trash may come back with an undo for 10 minutes"
                ));
            }
            Err(why) => {
                self.host
                    .audit(&format!("memory: {name} is still kept as retired: {why}"));
                self.notices.push(format!(
                    "{name}'s memories stay in the trash: undo cannot bring them back"
                ));
            }
            Ok(_) => {}
        }
        self.memory_book.store = None;
    }

    /// The agents retired in the last 10 minutes, each with when; one
    /// retired more than once has a record for each (r251).
    pub(crate) fn retired(&self) -> Result<alloc::vec::Vec<(String, u64)>, String> {
        let files = self.host.memory_files()?;
        let Some((_, text)) = files.iter().find(|(n, _)| n == RETIRED) else {
            return Ok(alloc::vec::Vec::new());
        };
        let mut lines = text.lines();
        if lines.next() != Some(RETIRED_HEADER) {
            return Ok(alloc::vec::Vec::new());
        }
        Ok(lines
            .filter_map(|line| {
                let (n, at) = line.split_once(' ')?;
                Some((String::from(n), at.parse().ok()?))
            })
            .collect())
    }

    /// Whether memory `memory` is agent `name`'s own: kept, and in its scope.
    fn agents_own(&mut self, name: &str, memory: u64) -> bool {
        let scope = Scope::Agent(name.to_string());
        self.memories()
            .ok()
            .and_then(|store| store.get(Who::Agent(name), memory))
            .is_some_and(|kept| kept.scope == scope)
    }

    /// An agent's edit of its own memory: held to the rules its remember is.
    fn agent_memory_edit(
        &mut self,
        id: u64,
        name: &str,
        memory: u64,
        text: Option<&str>,
        label: Label,
    ) -> Reply {
        let asker = Asker::Agent {
            name,
            may_write: true,
            text: text.unwrap_or_default(),
            label,
        };
        match kaimem::remember::decide(asker, false) {
            Verdict::Runs { text, .. } => {
                self.memory_edited_as(id, memory, &text, ran(), Who::Agent(name))
            }
            Verdict::Refused(why) => Reply::err(format!("Not changed: {why}")),
            Verdict::Asks { .. } => Reply::err("Not changed: an agent's memory never asks"),
        }
    }
}
