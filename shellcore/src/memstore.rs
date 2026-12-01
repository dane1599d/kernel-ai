//! The person's memories as the shell holds them (ADR 0013 §3, M2):
//! `kaimem`'s store, read from the `memory` volume on first use and written
//! back whole after each change; the purge of what was forgotten more than 10
//! minutes ago; the memories act's State line carries; and `undo` of a
//! memory row.
//!
//! The shell is the person here: every read and write is `Who::User`, since
//! an agent's step never reaches a memory row (`memrows`).

use crate::undo::MemoryUndo;
use crate::{Reply, Shell};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use kaimem::store::{Memories, Who};

/// The memories, and the words edits replaced, for `undo`.
#[derive(Clone, Debug, Default)]
pub(crate) struct MemoryBook {
    /// `None` until read from the volume; a read that failed leaves it so,
    /// and the next use tries again, so a store never overwrites the disk's
    /// with nothing.
    store: Option<Memories>,
    /// Each edit's replaced words, by key: in memory only, so the log never
    /// holds a memory's text, and a restart drops them (that undo then says
    /// so).
    edits: Vec<(u64, String)>,
    next_key: u64,
    /// The request whose call is a `memory_remember` or `memory_edit`, and
    /// that row: while it runs, every entry, audit line and model turn of it
    /// names the row and the memory, never the line's words, so forgetting
    /// leaves them nowhere on disk (the manager's default on M2).
    pub(crate) scrub: Option<(u64, &'static str)>,
    /// The line the running request's entry was logged with (`remember
    /// (memory 12)`, `list (5)`), which its model turn keeps too.
    pub(crate) logged: Option<String>,
}

impl MemoryBook {
    /// Keeps `text` for an undo: its key.
    pub(crate) fn keep_words(&mut self, text: String) -> u64 {
        self.next_key += 1;
        self.edits.push((self.next_key, text));
        self.next_key
    }
}

impl Shell {
    /// The store, read from the `memory` volume the first time; with what was
    /// forgotten more than 10 minutes ago purged, from the volume's snapshots
    /// too.
    pub(crate) fn memories(&mut self) -> Result<&mut Memories, String> {
        if self.memory_book.store.is_none() {
            let store = match self.host.memory_read()? {
                Some(file) => {
                    let loaded = Memories::load(&file)?;
                    for skipped in &loaded.skipped {
                        self.host.audit(&format!(
                            "memory: lines {}-{} left out: {:?}",
                            skipped.first, skipped.last, skipped.why
                        ));
                    }
                    loaded.memories
                }
                None => Memories::new(),
            };
            self.memory_book.store = Some(store);
        }
        let now = self.host.now_ns();
        let purged = match self.memory_book.store.as_mut() {
            Some(store) => store.purge(now),
            None => 0,
        };
        if purged > 0
            && let Err(why) = self.host.memory_purge()
        {
            self.host.audit(&format!("memory: the purge failed: {why}"));
        }
        self.memory_book
            .store
            .as_mut()
            .ok_or_else(|| String::from("the memories could not be read"))
    }

    /// Writes the store back to the `memory` volume.
    pub(crate) fn save_memories(&mut self) -> Result<(), String> {
        let text = self.memories()?.save();
        self.host.memory_write(&text)
    }

    /// What `memory_list` shows: each memory with its number, newest first.
    /// Its entry counts them, `list (5)` or `search (3 found)`: a query may
    /// hold a memory's words, so neither it nor what was shown is logged.
    pub(crate) fn memory_list(&mut self, id: u64, query: Option<&str>) -> Reply {
        let store = match self.memories() {
            Ok(store) => store,
            Err(why) => return Reply::err(format!("the memories could not be read: {why}")),
        };
        let shown = match query {
            Some(query) => store.search(Who::User, query),
            None => store.list(Who::User),
        };
        let (row, logged) = match query {
            Some(_) => ("memory_search", format!("search ({} found)", shown.len())),
            None => ("memory_list", format!("list ({})", shown.len())),
        };
        let lines: Vec<String> = shown
            .iter()
            .map(|m| format!("memory {}: {}", m.id, m.text))
            .collect();
        let how = crate::actions::How {
            form: crate::actlog::Form::Call,
            tier: agentabi::Tier::Run,
            consent: String::from("asked"),
        };
        self.memory_logged(id, &logged, row, how, Vec::new());
        if lines.is_empty() {
            return Reply::ok(String::from(match query {
                Some(_) => "no memory has those words",
                None => "Kai remembers nothing yet",
            }));
        }
        Reply::ok(lines.join("\n"))
    }

    /// The State act's request carries for `request`: the OS's `#{...}` and,
    /// after it, at most 3 memories the request shares a word with, within
    /// the line's 64 tokens (ADR 0013 §3's S13-4 amendment, as actbench's M8
    /// run 41882026542 placed them). Data for the model only: consent never
    /// reads it.
    pub(crate) fn state_for(&mut self, request: &str) -> String {
        let state = self.state_line().unwrap_or_default();
        let store = match self.memories() {
            Ok(store) => store,
            Err(_) => return state,
        };
        let kept = store.list(Who::User);
        let gap = if state.is_empty() { 0 } else { 2 };
        let room = llmproto::act::STATE_MAX_BYTES.saturating_sub(state.len() + gap);
        let memories = kaimem::prompt::state(&kept, request, room);
        match (state.is_empty(), memories.is_empty()) {
            (_, true) => state,
            (true, false) => memories,
            (false, false) => format!("{state}; {memories}"),
        }
    }

    /// `undo` of a memory row's change: memory `id` forgotten again, brought
    /// back (within 10 minutes), or given back the words an edit replaced.
    pub(crate) fn revert_memory(&mut self, id: u64, how: MemoryUndo) -> Result<String, String> {
        let now = self.host.now_ns();
        let wall = self.host.wall_ns();
        let said = match how {
            MemoryUndo::Forget => {
                self.memories()?.forget(Who::User, id, now)?;
                format!("memory {id} forgotten")
            }
            MemoryUndo::Restore => {
                self.memories()?.restore(Who::User, id, now)?;
                format!("memory {id} kept again")
            }
            MemoryUndo::Text(key) => {
                let at = self
                    .memory_book
                    .edits
                    .iter()
                    .position(|(k, _)| *k == key)
                    .ok_or_else(|| format!("memory {id}'s words before were not kept"))?;
                let before = self.memory_book.edits[at].1.clone();
                let replaced = self.memories()?.edit(Who::User, id, &before, wall)?;
                // The redo puts these back, under the same key.
                self.memory_book.edits[at].1 = replaced;
                format!("memory {id} as it was")
            }
        };
        self.save_memories()?;
        Ok(said)
    }
}
