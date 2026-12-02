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
//!   `kaimem::remember::decide` as `Asker::Agent`: text decided by Content is
//!   refused, and so is a directive (`kaimem::directive`), whoever writes it.
//!   An edit is held to the same.
//! - **Never the person's words.** The person's prompt carries scope `all`
//!   only (`kaimem::prompt`), so an agent's notes never stand in for what the
//!   user said. Entries name the agent and the memory's number, never its
//!   words; forget, the trash, undo (`undo <agent>`) and the purge are M2's.
//! - **No card.** The manifest's `memory` line is what the person approved
//!   for it, at install (P4's ask): these run without asking, within it.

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

/// What an agent is told of a memory it may not see: the same as for one
/// that does not exist.
fn no_memory(memory: u64) -> String {
    format!("no memory {memory}; memory_list shows them")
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
        match row {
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
        }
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
