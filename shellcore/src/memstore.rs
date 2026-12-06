//! The person's memories as the shell holds them (ADR 0013 §3, M2), on the
//! `memory` volume, one file per version of a memory (the manager's layout):
//!
//! - **`m<id>-<v>`** in the volume's root is version `v` of memory `id`: a
//!   one-record `kai-memory 1` file, written with `kaimem::record::encode`.
//!   No file holds two memories' words, and no name ever holds two versions,
//!   so `TrashRestore`, which brings back the newest item trashed at a path,
//!   brings back the one meant. The shell reads them all and loads their union
//!   into `kaimem`'s store, which keeps the rules (scope, the same text twice,
//!   at most 512, an agent's caps); a bad or doubled file is left out and audited, and of two
//!   live versions of one memory the highest is kept. A forget still reaches
//!   every live file of its id, those left out included.
//! - **[`HIGH_WATER`]** holds the next id and no words: ids are never used
//!   twice, after the sweep has dropped the highest too.
//! - **Forget** moves the memory's files to the volume's trash, and `undo`
//!   brings its file back from there, after a restart too, unless its words
//!   are kept again by then or the store is full. An edit writes version
//!   `v + 1` and trashes version `v`, in one `kai-fs` action, so a crash never
//!   leaves both; its undo trashes `v + 1` and brings `v` back, in one too.
//! - **The sweep** drops every trashed memory 10 minutes after it was
//!   trashed, for good, with every snapshot of the volume that holds it
//!   (`kai-fs`'s `TrashDrop`): forgetting really forgets.
//!
//! The store here is a cache of the volume, read again after each change.
//! The shell is the person, `Who::User`, but for a packaged agent's own
//! memories (row P3, `agentmem`), which it keeps, reads and changes as
//! `Who::Agent`, the store holding it to its own scope and its caps.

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

/// The file that holds the next memory id, and no words.
pub const HIGH_WATER: &str = "next";
/// [`HIGH_WATER`]'s first line.
const HIGH_WATER_HEADER: &str = "kai-memory-next 1";

/// One live file of a memory: its version, name, and the memory it holds if
/// it reads as one memory of its name.
#[derive(Clone, Debug)]
pub(crate) struct LiveFile {
    v: u64,
    name: String,
    memory: Option<Memory>,
}

/// The memories, as the volume last read gave them.
#[derive(Clone, Debug, Default)]
pub(crate) struct MemoryBook {
    /// `None` until read, and after each change, so the next use reads the
    /// volume again. A read that failed leaves it so.
    pub(crate) store: Option<Memories>,
    /// Every live file of each memory, highest version first, as the same
    /// read gave them: those the store left out too, which a forget reaches.
    live: BTreeMap<u64, Vec<LiveFile>>,
    /// The next id, as the same read gave it.
    next: u64,
    /// When the sweep last looked at the trash.
    swept_ns: Option<u64>,
    /// The request whose call is a memory row, and that row: while it runs,
    /// every entry, audit line and model turn of it names the row and the
    /// memory, never the line's words (the manager's default on M2).
    pub(crate) scrub: Option<(u64, &'static str)>,
    /// The line the running request's entry was logged with (`remember
    /// (memory 12)`, `list (5)`), which its model turn keeps too.
    pub(crate) logged: Option<String>,
    /// The data the running request sent the model, as the model saw it:
    /// the State's window title and selection, cleaned and cut, and the apps
    /// turn. Words from it make no memory (r204 item 9).
    pub(crate) sent: Option<Sent>,
    /// A Settings change waiting for the card (`crate::memsettings`).
    pub(crate) card: Option<crate::memsettings::MemoryCard>,
    /// The requests in which the model saw a memory since llm last took a
    /// `new`, newest last, at most [`IN_VIEW_MAX`]: the first whose State
    /// carried one, and every request after it, whose history held that one's
    /// answer. The model may have repeated the words in them, so their console
    /// log lines are masked once a `new` empties llm's conversation after a
    /// memory changed (`crate::unlog`).
    pub(crate) in_view: core::cell::RefCell<alloc::collections::VecDeque<u64>>,
    /// A request's State carried a memory since llm's last `new`, so each
    /// request's history may hold the model's answer to it: each joins
    /// [`Self::in_view`]. The person's own `new` ends that, and keeps those
    /// in it for the next memory change.
    pub(crate) follows: core::cell::Cell<bool>,
    /// The `new` that was to mask [`Self::in_view`] was refused, before the
    /// request with this id; the host sends it again, and once llm takes it
    /// those before that request are masked.
    pub(crate) in_view_owed: core::cell::Cell<Option<u64>>,
}

/// Requests [`MemoryBook::in_view`] keeps: as many as the kernel's log book
/// keeps lines, since an older one's lines have left it.
pub(crate) const IN_VIEW_MAX: usize = 64;

/// What a request sent the model besides its line.
#[derive(Clone, Debug, Default)]
pub(crate) struct Sent {
    pub(crate) values: Vec<String>,
    pub(crate) apps: String,
}

impl MemoryBook {
    /// Drops the cached store, so the next use reads the volume again.
    pub(crate) fn forget_cache(&mut self) {
        self.store = None;
    }
}

/// Version `v` of memory `id`'s file name.
pub(crate) fn file_name(id: u64, v: u64) -> String {
    format!("m{id}-{v}")
}

/// The memory and version a file name names: `m12-3` is memory 12's third.
pub(crate) fn file_id(name: &str) -> Option<(u64, u64)> {
    let (id, v) = name.strip_prefix('m')?.split_once('-')?;
    let number = |digits: &str| {
        let plain = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
        (plain && !digits.starts_with('0')).then(|| digits.parse().ok())?
    };
    Some((number(id)?, number(v)?))
}

/// [`HIGH_WATER`]'s text for next id `next`.
fn high_water(next: u64) -> String {
    format!("{HIGH_WATER_HEADER}\n{next}\n")
}

/// The next id [`HIGH_WATER`]'s `text` holds.
fn read_high_water(text: &str) -> Option<u64> {
    let mut lines = text.lines();
    (lines.next()? == HIGH_WATER_HEADER).then_some(())?;
    lines.next()?.parse().ok()
}

/// The one memory a `kai-memory 1` file `text` named `id` holds.
fn one_memory(id: u64, text: &str) -> Result<Memory, &'static str> {
    let decoded = record::decode(text).map_err(|_| "not a kai-memory 1 file")?;
    match decoded.memories.as_slice() {
        [memory] if memory.id == id && decoded.skipped.is_empty() => Ok(memory.clone()),
        _ => Err("not one memory of its name"),
    }
}

impl Shell {
    /// The store, read from the `memory` volume when it is not cached; the
    /// sweep runs first, at most once a minute.
    pub(crate) fn memories(&mut self) -> Result<&mut Memories, String> {
        self.sweep_memories();
        if self.memory_book.store.is_none() {
            self.read_memories()?;
        }
        self.memory_book
            .store
            .as_mut()
            .ok_or_else(|| String::from("the memories could not be read"))
    }

    /// Reads every `m<id>-<v>` file into one store, keeping every live file
    /// of each memory. Ids are never used twice: the next is past
    /// [`HIGH_WATER`]'s and every live and trashed file's.
    fn read_memories(&mut self) -> Result<(), String> {
        let files = self.host.memory_files()?;
        // The trash only raises the next id, which `next` keeps anyway: a
        // trash that cannot be read leaves the memories readable.
        let trashed = self.host.memory_trash_list().unwrap_or_else(|why| {
            self.host
                .audit(&format!("memory: the trash could not be read: {why}"));
            Vec::new()
        });
        let mut live: BTreeMap<u64, Vec<LiveFile>> = BTreeMap::new();
        let mut water = 0;
        for (name, text) in files {
            if name == HIGH_WATER {
                water = read_high_water(&text).unwrap_or(0);
                continue;
            }
            // The retired agents' names (`agentmem`), no memory.
            if name == crate::agentmem::RETIRED {
                continue;
            }
            let Some((id, v)) = file_id(&name) else {
                self.host
                    .audit(&format!("memory: {name} left out: not a memory's name"));
                continue;
            };
            let memory = match one_memory(id, &text) {
                Ok(memory) => Some(memory),
                Err(why) => {
                    self.host.audit(&format!("memory: {name} left out: {why}"));
                    None
                }
            };
            live.entry(id)
                .or_default()
                .push(LiveFile { v, name, memory });
        }
        let mut kept: Vec<Memory> = Vec::new();
        for (id, files) in live.iter_mut() {
            files.sort_by_key(|f| core::cmp::Reverse(f.v));
            // The highest version that reads; any other is left out.
            let Some(at) = files.iter().position(|f| f.memory.is_some()) else {
                continue;
            };
            kept.extend(files[at].memory.clone());
            for older in files.iter().skip(at + 1) {
                self.host.audit(&format!(
                    "memory: {} left out: a later version of memory {id} is kept",
                    older.name
                ));
            }
        }
        let next = live
            .keys()
            .copied()
            .chain(
                trashed
                    .iter()
                    .filter_map(|t| file_id(&t.name).map(|(id, _)| id)),
            )
            .max()
            .unwrap_or(0)
            .saturating_add(1)
            .max(water);
        let loaded = Memories::load(&record::encode(next, &kept))?;
        for skipped in &loaded.skipped {
            self.host
                .audit(&format!("memory: a file left out: {:?}", skipped.why));
        }
        self.memory_book.store = Some(loaded.memories);
        self.memory_book.live = live;
        self.memory_book.next = next;
        Ok(())
    }

    /// Drops for good every memory trashed 10 minutes ago or more, with the
    /// snapshots that hold it; at most once a minute. A restart keeps the
    /// trash, so a memory forgotten before it is dropped after it too. Run on
    /// each pass of the shell as well as on each use of the store.
    pub fn sweep_memories(&mut self) {
        self.settle_in_view();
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

    /// Runs `ops` as one change of the volume, every restored file's text
    /// checked by `check` first; the cache is read again.
    fn change_memories(
        &mut self,
        ops: &[MemoryOp<'_>],
        check: &mut dyn FnMut(&str) -> Result<(), String>,
    ) -> Result<Vec<Option<u64>>, String> {
        self.memory_book.store = None;
        self.host.memory_change(ops, check)
    }

    /// Every live file of memory `id`, highest version first; none for an id
    /// with none.
    fn live_files(&mut self, id: u64) -> Result<Vec<LiveFile>, String> {
        self.memories()?;
        Ok(self.memory_book.live.get(&id).cloned().unwrap_or_default())
    }

    /// Memory `id`'s words, as its live file holds them: the store's, or a
    /// file it left out (a doubled text), so a forget can still reach it.
    pub(crate) fn memory_words(&mut self, id: u64) -> Result<String, String> {
        if let Some(kept) = self.memories()?.get(Who::User, id) {
            return Ok(kept.text.clone());
        }
        self.live_files(id)?
            .iter()
            .find_map(|f| f.memory.as_ref().map(|m| m.text.clone()))
            .ok_or_else(|| format!("no memory {id}; memory_list shows them"))
    }

    /// Every memory with a live file, the store's and those it left out.
    pub(crate) fn memory_ids(&mut self) -> Result<Vec<u64>, String> {
        self.memories()?;
        Ok(self.memory_book.live.keys().copied().collect())
    }

    /// Writes new memory `memory` as its first version, and the next id past
    /// it, in one change.
    pub(crate) fn write_memory(&mut self, memory: &Memory) -> Result<(), String> {
        let text = record::encode(memory.id + 1, core::slice::from_ref(memory));
        let name = file_name(memory.id, 1);
        let water = high_water(self.memory_book.next.max(memory.id + 1));
        let ops = [
            MemoryOp::Write {
                name: &name,
                text: &text,
            },
            MemoryOp::Put {
                name: HIGH_WATER,
                text: &water,
            },
        ];
        self.change_memories(&ops, &mut |_| Ok(())).map(|_| ())
    }

    /// Writes `memory`, edited, as its next version and trashes the one
    /// before, in one change: the trash id of the one before. The next
    /// version is past every live and trashed one, so no name is used twice.
    pub(crate) fn replace_memory(&mut self, memory: &Memory) -> Result<Option<u64>, String> {
        let live = self.live_files(memory.id)?;
        let old = live
            .first()
            .map(|f| f.name.clone())
            .ok_or_else(|| format!("no memory {}", memory.id))?;
        let top = self
            .host
            .memory_trash_list()?
            .iter()
            .filter_map(|t| file_id(&t.name))
            .chain(live.iter().map(|f| (memory.id, f.v)))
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
        let trashed = self.change_memories(&ops, &mut |_| Ok(()))?;
        Ok(trashed.first().copied().flatten())
    }

    /// Moves every live file of memory `id` to the trash, those the store
    /// left out too, so none of its words stays: the trash id of its newest,
    /// which its undo brings back. The others are dropped after the 10
    /// minutes with it.
    pub(crate) fn trash_memory(&mut self, id: u64) -> Result<Option<u64>, String> {
        let names: Vec<String> = self.live_files(id)?.into_iter().map(|f| f.name).collect();
        if names.is_empty() {
            return Err(format!("no memory {id}"));
        }
        let ops: Vec<MemoryOp<'_>> = names.iter().map(|n| MemoryOp::Trash(n)).collect();
        let trashed = self.change_memories(&ops, &mut |_| Ok(()))?;
        Ok(trashed.first().copied().flatten())
    }

    /// Whether trash item `trash` is one of memory `id`'s files, trashed less
    /// than 10 minutes ago; why not, in `gone`'s words if it is gone for
    /// good. Item 0 is one whose trash id was lost after its change committed:
    /// its words may well be in the trash still, so the undo says it cannot
    /// find them rather than that they are gone.
    fn fresh(&mut self, id: u64, trash: u64, gone: String) -> Result<(), String> {
        if trash == 0 {
            return Err(format!(
                "this undo cannot find memory {id}'s file in the trash; the sweep drops it 10 minutes after it went"
            ));
        }
        let fresh = self.host.memory_trash_list()?.iter().any(|t| {
            t.trash == trash
                && file_id(&t.name).is_some_and(|(of, _)| of == id)
                && t.age_ns < FORGET_UNDO_NS
        });
        if fresh { Ok(()) } else { Err(gone) }
    }

    /// A check for a file brought back in place of memory `id`'s live ones:
    /// its words may not be kept already by another memory, nor may the store
    /// be full, or the store would leave one of the two out (r204 item 8).
    fn restore_check(
        &mut self,
        id: u64,
    ) -> Result<impl FnMut(&str) -> Result<(), String> + use<>, String> {
        let store = self.memories()?.clone();
        let next = self.memory_book.next;
        let others: Vec<Memory> = store
            .list(Who::User)
            .into_iter()
            .filter(|m| m.id != id)
            .cloned()
            .collect();
        // The packaged agents installed now: a memory of a removed one's
        // scope never comes back (row P3).
        let installed: Vec<String> = self
            .roster
            .iter()
            .filter(|agent| agent.manifest().is_some())
            .map(|agent| String::from(agent.name().as_str()))
            .collect();
        // Unread, nothing of a retired agent's may come back (r251).
        let retired = self.retired()?;
        Ok(move |text: &str| {
            let back = one_memory(id, text).map_err(String::from)?;
            if let record::Scope::Agent(owner) = &back.scope {
                // Not installed, or from before its name was retired: a
                // later agent under the name is not the one it was.
                let before_retire = retired
                    .iter()
                    .any(|(name, at)| name == owner && back.time <= *at);
                if !installed.contains(owner) || before_retire {
                    return Err(format!("memory {id} is a removed agent's"));
                }
                // The agents' caps hold for what comes back too.
                let own = others.iter().filter(|m| m.scope == back.scope).count();
                let agents = others
                    .iter()
                    .filter(|m| matches!(m.scope, record::Scope::Agent(_)))
                    .count();
                if own >= kaimem::store::MAX_PER_AGENT || agents >= kaimem::store::MAX_FOR_AGENTS {
                    return Err(format!(
                        "memory {id} cannot come back: {owner}, or the agents together, keep as many as they may"
                    ));
                }
            }
            let mut all = others.clone();
            all.push(back);
            let read = record::decode(&record::encode(next, &all))?;
            match read.skipped.first() {
                None => Ok(()),
                Some(skipped) => Err(format!(
                    "memory {id} cannot come back: {:?}; forget the other first",
                    skipped.why
                )),
            }
        })
    }

    /// Brings trashed item `trash` back, if it was trashed less than 10
    /// minutes ago and its words are not kept again.
    fn restore_memory(&mut self, id: u64, trash: u64) -> Result<(), String> {
        let gone =
            format!("memory {id} was not forgotten in the last 10 minutes; it is gone for good");
        self.fresh(id, trash, gone)?;
        let mut check = self.restore_check(id)?;
        self.change_memories(&[MemoryOp::Restore(trash)], &mut check)
            .map(|_| ())
    }

    /// What `memory_list` shows: each memory with its number, newest first.
    /// Its entry counts them, `list (5)` or `search (3 found)`: a query may
    /// hold a memory's words, so neither it nor what was shown is logged.
    /// For `agent`, only its own memories, never the person's or another's.
    pub(crate) fn memory_list_as(
        &mut self,
        id: u64,
        query: Option<&str>,
        agent: Option<&str>,
    ) -> Reply {
        let store = match self.memories() {
            Ok(store) => store,
            Err(why) => return Reply::err(format!("the memories could not be read: {why}")),
        };
        let who = agent.map_or(Who::User, Who::Agent);
        let mut shown = match query {
            Some(query) => store.search(who, query),
            None => store.list(who),
        };
        if let Some(agent) = agent {
            shown.retain(|m| matches!(&m.scope, record::Scope::Agent(own) if own == agent));
        }
        let (row, logged) = match query {
            Some(_) => ("memory_search", format!("search ({} found)", shown.len())),
            None => ("memory_list", format!("list ({})", shown.len())),
        };
        // The person sees whose each is: an agent's note is not their words.
        let lines: Vec<String> = shown
            .iter()
            .map(|m| match (&m.scope, agent) {
                (record::Scope::Agent(owner), None) => {
                    format!("memory {} ({owner}): {}", m.id, m.text)
                }
                _ => format!("memory {}: {}", m.id, m.text),
            })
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
        self.settle_in_view();
        let state = self.state_line().unwrap_or_default();
        let gap = if state.is_empty() { 0 } else { 2 };
        let room = llmproto::act::STATE_MAX_BYTES.saturating_sub(state.len() + gap);
        let memories = match self.memories() {
            Ok(store) => kaimem::prompt::state(&store.list(Who::User), request, room),
            Err(_) => String::new(),
        };
        // Its one caller, `try_act`, asks for the State of the request whose
        // id `ask_for_script` took last; the tests in `tests::unlog` fail if
        // that changes.
        let follows = &self.memory_book.follows;
        follows.set(follows.get() || !memories.is_empty());
        let mut in_view = self.memory_book.in_view.borrow_mut();
        if follows.get() {
            in_view.push_back(self.next_id.saturating_sub(1));
            while in_view.len() > IN_VIEW_MAX {
                in_view.pop_front();
            }
        }
        drop(in_view);
        match (state.is_empty(), memories.is_empty()) {
            (_, true) => state,
            (true, false) => memories,
            (false, false) => format!("{state}; {memories}"),
        }
    }

    /// `undo` of a memory row's change, and its redo: memory `id` trashed
    /// again, brought back from the trash (within 10 minutes), or its file
    /// before an edit brought back in place of the one after it. Each empties
    /// llm's conversation, so words the model echoed do not outlive the change.
    pub(crate) fn revert_memory(
        &mut self,
        id: u64,
        how: MemoryUndo,
    ) -> Result<(String, MemoryUndo), String> {
        let scope_all = |shell: &mut Self| {
            shell
                .memories()
                .ok()
                .and_then(|store| store.get(Who::User, id))
                .map(|kept| kept.scope == record::Scope::All)
        };
        let before = scope_all(self);
        let done = match how {
            MemoryUndo::Forget => {
                let trash = self.trash_memory(id)?;
                // An id the trash could not then name: the forget stands, and
                // its redo refuses (no item 0), never brings back another.
                let redo = MemoryUndo::Restore(trash.unwrap_or(0));
                (format!("memory {id} forgotten"), redo)
            }
            MemoryUndo::Restore(trash) => {
                self.restore_memory(id, trash)?;
                (format!("memory {id} kept again"), MemoryUndo::Forget)
            }
            MemoryUndo::Edit(trash) => {
                // The version now goes and the one before comes back, in one
                // change: each is the newest at its own name.
                let gone = format!(
                    "memory {id}'s words before were trashed over 10 minutes ago; they are gone for good"
                );
                self.fresh(id, trash, gone)?;
                let now = self
                    .live_files(id)?
                    .first()
                    .map(|f| f.name.clone())
                    .ok_or_else(|| format!("no memory {id}"))?;
                let mut check = self.restore_check(id)?;
                let ops = [MemoryOp::Trash(&now), MemoryOp::Restore(trash)];
                let newer = self.change_memories(&ops, &mut check)?;
                // As for a forget: a lost trash id makes a redo that refuses.
                let newer = newer.first().copied().flatten().unwrap_or(0);
                (format!("memory {id} as it was"), MemoryUndo::Edit(newer))
            }
        };
        // Only the person's words reach llm's conversation: one the store
        // cannot place, before or after, counts as theirs.
        if before.or_else(|| scope_all(self)).unwrap_or(true) {
            self.forget_conversation();
        }
        Ok(done)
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
            "m12-1-2", "m 1-1", "next",
        ] {
            assert_eq!(file_id(name), None, "{name}");
        }
    }

    #[test]
    fn the_high_water_file_holds_a_number_and_no_words() {
        assert_eq!(read_high_water(&high_water(13)), Some(13));
        assert_eq!(high_water(13), "kai-memory-next 1\n13\n");
        assert_eq!(read_high_water("kai-memory 1\n13\n"), None);
    }
}
