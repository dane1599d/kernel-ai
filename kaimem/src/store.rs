//! The memories, and forgetting that really forgets: `forget` can be undone
//! for [`FORGET_UNDO_NS`], then [`Memories::purge`] drops the record for good.
//! The `memory` volume keeps its snapshots for one hour, so a purged memory is
//! gone from them within the hour too (ADR 0013 §3).
//!
//! Every read and write names who does it ([`Who`]), and the store keeps the
//! scope rule itself (C on #650): the user reads and writes every memory; an
//! agent reads and writes only its own (ADR 0013 §3; row P3), never the
//! person's (`all`) nor another agent's.
//!
//! An agent's scope is held to [`MAX_PER_AGENT`], and every agent's together
//! to [`MAX_FOR_AGENTS`], half the store, so the person always has at least
//! `MAX_MEMORIES - MAX_FOR_AGENTS` (256) places for their own remember and
//! the undo of their forget; above that, free room is open to agents until
//! they hold 256 together. The shell holds an undo that brings an agent's
//! memory back to the same caps.

use crate::record::{self, Memory, Scope, Skipped, is_agent_name, text_problem};

pub use crate::record::MAX_MEMORIES;
/// The most memories one agent's scope keeps.
pub const MAX_PER_AGENT: usize = 64;
/// The most memories every agent's scope keeps together: half the store.
pub const MAX_FOR_AGENTS: usize = MAX_MEMORIES / 2;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// How long a forgotten memory can be brought back: 10 minutes.
pub const FORGET_UNDO_NS: u64 = 10 * 60 * 1_000_000_000;

/// Who reads or writes: the shell (the user), or an agent by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Who<'a> {
    User,
    Agent(&'a str),
}

impl Who<'_> {
    fn sees(&self, scope: &Scope) -> bool {
        match (self, scope) {
            (Who::User, _) => true,
            (Who::Agent(name), Scope::Agent(own)) => *name == own,
            (Who::Agent(_), Scope::All) => false,
        }
    }

    fn writes(&self, scope: &Scope) -> bool {
        match (self, scope) {
            (Who::User, _) => true,
            (Who::Agent(name), Scope::Agent(own)) => *name == own,
            (Who::Agent(_), Scope::All) => false,
        }
    }
}

/// What [`Memories::load`] read: the store, and every record it left out.
#[must_use]
#[derive(Clone, Debug)]
pub struct Loaded {
    pub memories: Memories,
    pub skipped: Vec<Skipped>,
}

/// The memories, and those forgotten within the undo window.
#[derive(Clone, Debug)]
pub struct Memories {
    kept: Vec<Memory>,
    /// Each with when it was forgotten.
    forgotten: Vec<(Memory, u64)>,
    /// The id the next memory gets; never one handed out before.
    next: u64,
}

impl Default for Memories {
    fn default() -> Self {
        Self {
            kept: Vec::new(),
            forgotten: Vec::new(),
            next: 1,
        }
    }
}

impl Memories {
    pub fn new() -> Self {
        Self::default()
    }

    /// The store a `kai-memory 1` file holds, and every record left out. A bad
    /// header or another version refuses the file; a bad record is skipped and
    /// reported ([`record::decode`]), and so are a text its scope already keeps
    /// and a record past [`MAX_MEMORIES`], so what loads keeps the store's rules.
    /// What was skipped is gone from the file at the next save: the caller says so.
    pub fn load(file: &str) -> Result<Loaded, String> {
        let read = record::decode(file)?;
        Ok(Loaded {
            memories: Self {
                kept: read.memories,
                forgotten: Vec::new(),
                next: read.next,
            },
            skipped: read.skipped,
        })
    }

    /// The memories kept and the next id, as a `kai-memory 1` file. Forgotten
    /// ones are not in it, so a purge needs no rewrite.
    pub fn save(&self) -> String {
        record::encode(self.next, &self.kept)
    }

    /// Keeps `text` for `scope`, written by `who`: its new id. A text already
    /// kept for that scope gives the id it has.
    pub fn remember(
        &mut self,
        who: Who,
        text: &str,
        scope: Scope,
        source: u64,
        time: u64,
    ) -> Result<u64, String> {
        if !who.writes(&scope) {
            return Err(String::from("an agent writes only its own memories"));
        }
        // `all` is the file's word for memories that every agent sees: an agent so
        // named would be read back as everyone's, and a scope the file cannot hold
        // would make the whole file unreadable.
        if let Scope::Agent(name) = &scope
            && (!is_agent_name(name) || name == "all")
        {
            return Err(String::from(
                "a memory is for all agents or for one agent by a name it can keep",
            ));
        }
        let text = text.trim();
        if let Some(why) = text_problem(text) {
            return Err(String::from(why));
        }
        if let Some(same) = self.same(&scope, text) {
            return Ok(same.id);
        }
        if self.kept.len() >= MAX_MEMORIES {
            return Err(format!(
                "Kai keeps at most {MAX_MEMORIES} memories; forget some first"
            ));
        }
        if let Some(full) = self.agents_full(&scope) {
            return Err(full);
        }
        // A file read back may name the last id there is (bug hunt H2-6). No
        // id is handed out twice, so this memory is refused instead.
        let id = self.next;
        let Some(next) = id.checked_add(1) else {
            return Err(String::from("Kai has no memory ids left"));
        };
        self.next = next;
        self.kept.push(Memory {
            id,
            time,
            source,
            scope,
            text: text.to_string(),
        });
        Ok(id)
    }

    /// Why one more memory of `scope` would take an agent past its cap, or
    /// the agents together past theirs; `None` for room, or for `all`.
    fn agents_full(&self, scope: &Scope) -> Option<String> {
        let Scope::Agent(name) = scope else {
            return None;
        };
        let own = self.kept.iter().filter(|m| m.scope == *scope).count();
        if own >= MAX_PER_AGENT {
            return Some(format!(
                "{name} keeps at most {MAX_PER_AGENT} memories; forget some first"
            ));
        }
        let agents = self
            .kept
            .iter()
            .filter(|m| matches!(m.scope, Scope::Agent(_)))
            .count();
        (agents >= MAX_FOR_AGENTS).then(|| {
            format!(
                "agents keep at most {MAX_FOR_AGENTS} memories together; the rest are the person's"
            )
        })
    }

    fn same(&self, scope: &Scope, text: &str) -> Option<&Memory> {
        self.kept
            .iter()
            .find(|m| m.scope == *scope && m.text.eq_ignore_ascii_case(text))
    }

    /// Memory `id`, if `who` may see it.
    pub fn get(&self, who: Who, id: u64) -> Option<&Memory> {
        self.kept.iter().find(|m| m.id == id && who.sees(&m.scope))
    }

    /// What `who` may see, newest first.
    pub fn list(&self, who: Who) -> Vec<&Memory> {
        let mut seen: Vec<&Memory> = self.kept.iter().filter(|m| who.sees(&m.scope)).collect();
        seen.sort_by(|a, b| b.time.cmp(&a.time).then(b.id.cmp(&a.id)));
        seen
    }

    /// What `who` may see whose text has every word of `query`, newest first.
    pub fn search(&self, who: Who, query: &str) -> Vec<&Memory> {
        let words: Vec<String> = query
            .split_whitespace()
            .map(str::to_ascii_lowercase)
            .collect();
        self.list(who)
            .into_iter()
            .filter(|m| {
                let text = m.text.to_ascii_lowercase();
                words.iter().all(|w| text.contains(w.as_str()))
            })
            .collect()
    }

    /// The position of memory `id` if `who` may write it; one it may not see
    /// is reported as missing, so its id says nothing.
    fn writable(&self, who: Who, id: u64) -> Result<usize, String> {
        let at = self
            .kept
            .iter()
            .position(|m| m.id == id && who.sees(&m.scope))
            .ok_or_else(|| format!("no memory {id}"))?;
        match who.writes(&self.kept[at].scope) {
            true => Ok(at),
            false => Err(format!("memory {id} is for all; only the user changes it")),
        }
    }

    /// Changes memory `id`'s text: the text it had, for undo.
    pub fn edit(&mut self, who: Who, id: u64, text: &str, time: u64) -> Result<String, String> {
        let text = text.trim();
        if let Some(why) = text_problem(text) {
            return Err(String::from(why));
        }
        let at = self.writable(who, id)?;
        // Nothing is kept twice: another memory of the scope that says the same is
        // the one to keep (it is in the scope `who` can see, so naming it tells
        // nothing).
        let scope = &self.kept[at].scope;
        if let Some(same) = self
            .kept
            .iter()
            .find(|m| m.id != id && m.scope == *scope && m.text.eq_ignore_ascii_case(text))
        {
            return Err(format!("memory {} already says that", same.id));
        }
        let memory = &mut self.kept[at];
        memory.time = time;
        Ok(core::mem::replace(&mut memory.text, text.to_string()))
    }

    /// Forgets memory `id`; [`Self::restore`] brings it back within
    /// [`FORGET_UNDO_NS`].
    pub fn forget(&mut self, who: Who, id: u64, now: u64) -> Result<(), String> {
        let at = self.writable(who, id)?;
        let memory = self.kept.remove(at);
        self.forgotten.push((memory, now));
        Ok(())
    }

    /// Forgets every memory `who` may write: how many.
    pub fn forget_all(&mut self, who: Who, now: u64) -> usize {
        let (gone, kept): (Vec<Memory>, Vec<Memory>) =
            self.kept.drain(..).partition(|m| who.writes(&m.scope));
        self.kept = kept;
        let count = gone.len();
        self.forgotten
            .extend(gone.into_iter().map(|memory| (memory, now)));
        count
    }

    /// Undoes `forget` of `id`, if it is within the window. When the same text
    /// was kept again since, the two are one: the restore keeps the newer, so
    /// nothing is kept twice (C on #650).
    pub fn restore(&mut self, who: Who, id: u64, now: u64) -> Result<(), String> {
        self.purge(now);
        let at = self
            .forgotten
            .iter()
            .position(|(m, _)| m.id == id && who.writes(&m.scope))
            .ok_or_else(|| format!("memory {id} was not forgotten in the last 10 minutes"))?;
        let (back, _) = &self.forgotten[at];
        let kept_again = self.same(&back.scope, &back.text).is_some();
        if !kept_again && self.kept.len() >= MAX_MEMORIES {
            // Still forgotten, so it can be restored when there is room.
            return Err(format!(
                "Kai keeps at most {MAX_MEMORIES} memories; forget some first"
            ));
        }
        // The agents' caps hold for what comes back too (rc45).
        if !kept_again && let Some(full) = self.agents_full(&back.scope) {
            return Err(full);
        }
        let (memory, _) = self.forgotten.remove(at);
        if !kept_again {
            self.kept.push(memory);
        }
        Ok(())
    }

    /// Drops for good what was forgotten more than [`FORGET_UNDO_NS`] ago:
    /// how many. The wiring calls it on a timer, so a forgotten text leaves
    /// memory within the window too.
    pub fn purge(&mut self, now: u64) -> usize {
        let before = self.forgotten.len();
        self.forgotten
            .retain(|(_, at)| now.saturating_sub(*at) < FORGET_UNDO_NS);
        before - self.forgotten.len()
    }

    /// How many forgotten memories can still be brought back.
    pub fn restorable(&self) -> usize {
        self.forgotten.len()
    }
}
