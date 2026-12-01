//! The person's memories as the shell holds them (ADR 0013 §3, M2), on the
//! `memory` volume, one file per memory (the manager's layout):
//!
//! - **`m<id>`** in the volume's root is memory `id`: a one-record
//!   `kai-memory 1` file, written with `kaimem::record::encode`. No file holds
//!   two memories' words. The shell reads them all and loads their union into
//!   `kaimem`'s store, which keeps the rules (scope, the same text twice, at
//!   most 512); a bad or doubled file is left out and audited.
//! - **Forget** moves `m<id>` to the volume's trash, and `undo` brings it back
//!   from there, after a restart too. An edit writes a new `m<id>` and trashes
//!   the old one.
//! - **The sweep** drops every trashed memory 10 minutes after it was trashed,
//!   for good, with every snapshot of the volume that holds it (`kai-fs`'s
//!   `TrashDrop`): forgetting really forgets.
//!
//! The store here is a cache of the volume, read again after each change. The
//! shell is the person: every read and write is `Who::User`, since an agent's
//! step never reaches a memory row (`memrows`).

use crate::undo::MemoryUndo;
use crate::{Reply, Shell};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use kaimem::record::{self, Memory};
use kaimem::store::{FORGET_UNDO_NS, Memories, Who};

/// How often the sweep looks at the trash, at most: once a minute.
const SWEEP_EVERY_NS: u64 = 60 * 1_000_000_000;

/// The memories, as the volume last read gave them.
#[derive(Clone, Debug, Default)]
pub(crate) struct MemoryBook {
    /// `None` until read, and after each change, so the next use reads the
    /// volume again. A read that failed leaves it so.
    store: Option<Memories>,
    /// When the sweep last looked at the trash.
    swept_ns: Option<u64>,
    /// The request whose call is a memory row, and that row: while it runs,
    /// every entry, audit line and model turn of it names the row and the
    /// memory, never the line's words (the manager's default on M2).
    pub(crate) scrub: Option<(u64, &'static str)>,
    /// The line the running request's entry was logged with (`remember
    /// (memory 12)`, `list (5)`), which its model turn keeps too.
    pub(crate) logged: Option<String>,
}

/// Memory `id`'s file name.
pub(crate) fn file_name(id: u64) -> String {
    format!("m{id}")
}

/// The memory a file name names: `m12` is 12.
fn file_id(name: &str) -> Option<u64> {
    let digits = name.strip_prefix('m')?;
    let plain = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
    (plain && !digits.starts_with('0')).then(|| digits.parse().ok())?
}

impl Shell {
    /// The store, read from the `memory` volume when it is not cached; the
    /// sweep runs first, at most once a minute.
    pub(crate) fn memories(&mut self) -> Result<&mut Memories, String> {
        self.sweep_memories();
        if self.memory_book.store.is_none() {
            let store = self.read_memories()?;
            self.memory_book.store = Some(store);
        }
        self.memory_book
            .store
            .as_mut()
            .ok_or_else(|| String::from("the memories could not be read"))
    }

    /// Reads every `m<id>` file into one store. Ids are never used twice: the
    /// next is past every file's and every trashed one's, so a memory brought
    /// back from the trash never meets another of its id.
    fn read_memories(&mut self) -> Result<Memories, String> {
        let files = self.host.memory_files()?;
        let trashed = self.host.memory_trash_list()?;
        let mut kept: Vec<Memory> = Vec::new();
        for (name, text) in files {
            let read = file_id(name.as_str()).ok_or("not a memory's name");
            let one = read.and_then(|id| {
                let decoded = record::decode(&text).map_err(|_| "not a kai-memory 1 file")?;
                match decoded.memories.as_slice() {
                    [memory] if memory.id == id => Ok(memory.clone()),
                    _ => Err("not one memory of its name"),
                }
            });
            match one {
                Ok(memory) => kept.push(memory),
                Err(why) => self.host.audit(&format!("memory: {name} left out: {why}")),
            }
        }
        let next = kept
            .iter()
            .map(|m| m.id)
            .chain(trashed.iter().filter_map(|t| file_id(&t.name)))
            .max()
            .unwrap_or(0)
            + 1;
        let loaded = Memories::load(&record::encode(next, &kept))?;
        for skipped in &loaded.skipped {
            self.host
                .audit(&format!("memory: a file left out: {:?}", skipped.why));
        }
        Ok(loaded.memories)
    }

    /// Drops for good every memory trashed 10 minutes ago or more, with the
    /// snapshots that hold it; at most once a minute. A restart keeps the
    /// trash, so a memory forgotten before it is dropped after it too.
    pub(crate) fn sweep_memories(&mut self) {
        let now = self.host.now_ns();
        if let Some(at) = self.memory_book.swept_ns
            && now.saturating_sub(at) < SWEEP_EVERY_NS
        {
            return;
        }
        self.memory_book.swept_ns = Some(now);
        let Ok(trashed) = self.host.memory_trash_list() else {
            return;
        };
        for item in trashed {
            if item.age_ns < FORGET_UNDO_NS || file_id(&item.name).is_none() {
                continue;
            }
            if let Err(why) = self.host.memory_drop(item.trash) {
                self.host
                    .audit(&format!("memory: {} was not dropped: {why}", item.name));
            }
        }
    }

    /// Writes memory `memory` as its own file; the cache is read again.
    pub(crate) fn write_memory(&mut self, memory: &Memory) -> Result<(), String> {
        self.memory_book.store = None;
        let text = record::encode(memory.id + 1, core::slice::from_ref(memory));
        self.host.memory_write(&file_name(memory.id), &text)
    }

    /// Moves memory `id`'s file to the trash: its trash id.
    pub(crate) fn trash_memory(&mut self, id: u64) -> Result<u64, String> {
        self.memory_book.store = None;
        self.host.memory_trash(&file_name(id))
    }

    /// Brings trashed item `trash` back, if it was trashed less than 10
    /// minutes ago.
    fn restore_memory(&mut self, id: u64, trash: u64) -> Result<(), String> {
        self.memory_book.store = None;
        let trashed = self.host.memory_trash_list()?;
        let item = trashed
            .iter()
            .find(|t| t.trash == trash && t.name == file_name(id))
            .filter(|t| t.age_ns < FORGET_UNDO_NS);
        if item.is_none() {
            return Err(format!(
                "memory {id} was not forgotten in the last 10 minutes; it is gone for good"
            ));
        }
        self.host.memory_restore(trash)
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

    /// `undo` of a memory row's change, and its redo: memory `id` trashed
    /// again, brought back from the trash (within 10 minutes), or its file
    /// before an edit brought back in place of the one after it.
    pub(crate) fn revert_memory(
        &mut self,
        id: u64,
        how: MemoryUndo,
    ) -> Result<(String, MemoryUndo), String> {
        match how {
            MemoryUndo::Forget => {
                let trash = self.trash_memory(id)?;
                Ok((format!("memory {id} forgotten"), MemoryUndo::Restore(trash)))
            }
            MemoryUndo::Restore(trash) => {
                self.restore_memory(id, trash)?;
                Ok((format!("memory {id} kept again"), MemoryUndo::Forget))
            }
            MemoryUndo::Edit(trash) => {
                // Checked before the newer file goes, so a refused undo
                // leaves both where they are.
                let fresh = self
                    .host
                    .memory_trash_list()?
                    .iter()
                    .any(|t| t.trash == trash && t.age_ns < FORGET_UNDO_NS);
                if !fresh {
                    return Err(format!(
                        "memory {id}'s words before were trashed over 10 minutes ago; they are gone for good"
                    ));
                }
                let newer = self.trash_memory(id)?;
                if let Err(why) = self.restore_memory(id, trash) {
                    let _ = self.restore_memory(id, newer);
                    return Err(why);
                }
                Ok((format!("memory {id} as it was"), MemoryUndo::Edit(newer)))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_names_its_memory_only_as_m_and_digits() {
        assert_eq!(file_id("m12"), Some(12));
        assert_eq!(file_name(12), "m12");
        for name in ["m", "m012", "m1x", "12", "M12", "m-1", "m 1"] {
            assert_eq!(file_id(name), None, "{name}");
        }
    }
}
