//! The person's memories as the shell holds them (ADR 0013 §3, M2), on the
//! `memory` volume, one file per memory (the manager's layout):
//!
//! - **`m<id>-<v>`** in the volume's root is version `v` of memory `id`: a
//!   one-record `kai-memory 1` file, written with `kaimem::record::encode`.
//!   No file holds two memories' words, and no name ever holds two versions,
//!   so `TrashRestore`, which brings back the newest item trashed at a path,
//!   brings back the one meant. The shell reads them all and loads their union
//!   into `kaimem`'s store, which keeps the rules (scope, the same text twice,
//!   at most 512); a bad or doubled file is left out and audited, and of two
//!   live versions of one memory the highest is kept.
//! - **Forget** moves the memory's file to the volume's trash, and `undo`
//!   brings it back from there, after a restart too. An edit writes version
//!   `v + 1` and trashes version `v`, in one `kai-fs` action, so a crash never
//!   leaves both; its undo trashes `v + 1` and brings `v` back, in one too.
//! - **The sweep** drops every trashed memory 10 minutes after it was trashed,
//!   for good, with every snapshot of the volume that holds it (`kai-fs`'s
//!   `TrashDrop`): forgetting really forgets.
//!
//! The store here is a cache of the volume, read again after each change. The
//! shell is the person: every read and write is `Who::User`, since an agent's
//! step never reaches a memory row (`memrows`).

use crate::host::MemoryOp;
use crate::undo::MemoryUndo;
use crate::{Reply, Shell};
use alloc::collections::BTreeMap;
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
    /// Each kept memory's version on the volume, as the same read gave it,
    /// and the older live versions left out, which a forget trashes too.
    versions: BTreeMap<u64, (u64, Vec<u64>)>,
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

/// Version `v` of memory `id`'s file name.
pub(crate) fn file_name(id: u64, v: u64) -> String {
    format!("m{id}-{v}")
}

/// The memory and version a file name names: `m12-3` is memory 12's third.
fn file_id(name: &str) -> Option<(u64, u64)> {
    let (id, v) = name.strip_prefix('m')?.split_once('-')?;
    let number = |digits: &str| {
        let plain = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
        (plain && !digits.starts_with('0')).then(|| digits.parse().ok())?
    };
    Some((number(id)?, number(v)?))
}

impl Shell {
    /// The store, read from the `memory` volume when it is not cached; the
    /// sweep runs first, at most once a minute.
    pub(crate) fn memories(&mut self) -> Result<&mut Memories, String> {
        self.sweep_memories();
        if self.memory_book.store.is_none() {
            let (store, versions) = self.read_memories()?;
            self.memory_book.store = Some(store);
            self.memory_book.versions = versions;
        }
        self.memory_book
            .store
            .as_mut()
            .ok_or_else(|| String::from("the memories could not be read"))
    }

    /// Reads every `m<id>-<v>` file into one store, with each memory's
    /// version. Ids are never used twice: the next is past every file's and
    /// every trashed one's, so a memory brought back from the trash never
    /// meets another of its id.
    #[allow(clippy::type_complexity)]
    fn read_memories(&mut self) -> Result<(Memories, BTreeMap<u64, (u64, Vec<u64>)>), String> {
        let files = self.host.memory_files()?;
        let trashed = self.host.memory_trash_list()?;
        // Each memory's highest live version; any other is left out.
        let mut newest: BTreeMap<u64, (u64, Memory)> = BTreeMap::new();
        let mut stale: Vec<(u64, u64)> = Vec::new();
        for (name, text) in files {
            let read = file_id(name.as_str()).ok_or("not a memory's name");
            let one = read.and_then(|(id, v)| {
                let decoded = record::decode(&text).map_err(|_| "not a kai-memory 1 file")?;
                match decoded.memories.as_slice() {
                    [memory] if memory.id == id => Ok((id, v, memory.clone())),
                    _ => Err("not one memory of its name"),
                }
            });
            let (id, v, memory) = match one {
                Ok(one) => one,
                Err(why) => {
                    self.host.audit(&format!("memory: {name} left out: {why}"));
                    continue;
                }
            };
            let older = match newest.get(&id) {
                Some(&(kept, _)) if kept > v => Some(v),
                Some(&(kept, _)) => newest.insert(id, (v, memory)).map(|_| kept),
                None => {
                    newest.insert(id, (v, memory));
                    None
                }
            };
            if let Some(older) = older {
                stale.push((id, older));
                self.host.audit(&format!(
                    "memory: {} left out: a later version of memory {id} is kept",
                    file_name(id, older)
                ));
            }
        }
        let next = newest
            .keys()
            .copied()
            .chain(
                trashed
                    .iter()
                    .filter_map(|t| file_id(&t.name).map(|(id, _)| id)),
            )
            .max()
            .unwrap_or(0)
            + 1;
        let mut versions: BTreeMap<u64, (u64, Vec<u64>)> = newest
            .iter()
            .map(|(&id, &(v, _))| (id, (v, Vec::new())))
            .collect();
        for (id, v) in stale {
            if let Some((_, older)) = versions.get_mut(&id) {
                older.push(v);
            }
        }
        let kept: Vec<Memory> = newest.into_values().map(|(_, memory)| memory).collect();
        let loaded = Memories::load(&record::encode(next, &kept))?;
        for skipped in &loaded.skipped {
            self.host
                .audit(&format!("memory: a file left out: {:?}", skipped.why));
        }
        Ok((loaded.memories, versions))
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

    /// Runs `ops` as one change of the volume; the cache is read again.
    fn change_memories(&mut self, ops: &[MemoryOp<'_>]) -> Result<Vec<u64>, String> {
        self.memory_book.store = None;
        self.host.memory_change(ops)
    }

    /// Memory `id`'s file now, as the last read gave it.
    fn live_name(&mut self, id: u64) -> Result<String, String> {
        self.memories()?;
        let v = self.memory_book.versions.get(&id).map(|(v, _)| *v);
        v.map(|v| file_name(id, v))
            .ok_or_else(|| format!("no memory {id}"))
    }

    /// The trash id of the one item a change trashed.
    fn trashed_one(ids: Vec<u64>) -> Result<u64, String> {
        ids.first()
            .copied()
            .ok_or_else(|| String::from("nothing went to the trash"))
    }

    /// Writes new memory `memory` as its first version.
    pub(crate) fn write_memory(&mut self, memory: &Memory) -> Result<(), String> {
        let text = record::encode(memory.id + 1, core::slice::from_ref(memory));
        let name = file_name(memory.id, 1);
        self.change_memories(&[MemoryOp::Write {
            name: &name,
            text: &text,
        }])
        .map(|_| ())
    }

    /// Writes `memory`, edited, as its next version and trashes the one
    /// before, in one change: the trash id of the one before. The next
    /// version is past every live and trashed one, so no name is used twice.
    pub(crate) fn replace_memory(&mut self, memory: &Memory) -> Result<u64, String> {
        let old = self.live_name(memory.id)?;
        let top = self
            .host
            .memory_trash_list()?
            .iter()
            .filter_map(|t| file_id(&t.name))
            .chain(file_id(&old))
            .filter(|&(id, _)| id == memory.id)
            .map(|(_, v)| v)
            .max()
            .unwrap_or(0);
        let text = record::encode(memory.id + 1, core::slice::from_ref(memory));
        let new = file_name(memory.id, top + 1);
        let ops = [
            MemoryOp::Write {
                name: &new,
                text: &text,
            },
            MemoryOp::Trash(&old),
        ];
        Self::trashed_one(self.change_memories(&ops)?)
    }

    /// Moves memory `id`'s file to the trash, with any older live version
    /// left out of the store, so none of its words stays: the trash id of
    /// its file, which its undo brings back. The older ones are dropped
    /// after the 10 minutes with it.
    pub(crate) fn trash_memory(&mut self, id: u64) -> Result<u64, String> {
        let name = self.live_name(id)?;
        let older: Vec<String> = self
            .memory_book
            .versions
            .get(&id)
            .map(|(_, older)| older.iter().map(|&v| file_name(id, v)).collect())
            .unwrap_or_default();
        let ops: Vec<MemoryOp<'_>> = core::iter::once(name.as_str())
            .chain(older.iter().map(String::as_str))
            .map(MemoryOp::Trash)
            .collect();
        Self::trashed_one(self.change_memories(&ops)?)
    }

    /// Whether trash item `trash` is one of memory `id`'s files, trashed less
    /// than 10 minutes ago.
    fn fresh(&mut self, id: u64, trash: u64) -> Result<bool, String> {
        Ok(self.host.memory_trash_list()?.iter().any(|t| {
            t.trash == trash
                && file_id(&t.name).is_some_and(|(of, _)| of == id)
                && t.age_ns < FORGET_UNDO_NS
        }))
    }

    /// Brings trashed item `trash` back, if it was trashed less than 10
    /// minutes ago.
    fn restore_memory(&mut self, id: u64, trash: u64) -> Result<(), String> {
        if !self.fresh(id, trash)? {
            return Err(format!(
                "memory {id} was not forgotten in the last 10 minutes; it is gone for good"
            ));
        }
        self.change_memories(&[MemoryOp::Restore(trash)])
            .map(|_| ())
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
                // The version now goes and the one before comes back, in one
                // change: each is the newest at its own name.
                if !self.fresh(id, trash)? {
                    return Err(format!(
                        "memory {id}'s words before were trashed over 10 minutes ago; they are gone for good"
                    ));
                }
                let now = self.live_name(id)?;
                let ops = [MemoryOp::Trash(&now), MemoryOp::Restore(trash)];
                let newer = Self::trashed_one(self.change_memories(&ops)?)?;
                Ok((format!("memory {id} as it was"), MemoryUndo::Edit(newer)))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_names_its_memory_and_version_only_as_m_digits_dash_digits() {
        assert_eq!(file_id("m12-3"), Some((12, 3)));
        assert_eq!(file_name(12, 3), "m12-3");
        for name in [
            "m", "m12", "m12-", "m-1", "m012-1", "m12-01", "m12-0", "m1x-1", "12-1", "M12-1",
            "m12-1-2", "m 1-1",
        ] {
            assert_eq!(file_id(name), None, "{name}");
        }
    }
}
