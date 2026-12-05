//! The walk: everything changed since the index's generation, in batches that
//! each commit whole.
//!
//! 1. Each changed file is read and indexed again.
//! 2. Each changed folder whose path is not the one it had when it was last
//!    listed whole (moved, made, or not yet seen since the agent started) is
//!    listed and reconciled: a file indexed at another path is re-keyed to its
//!    new one with the chunks it has, one at another generation than the one
//!    indexed (or not indexed) is read, one the scope does not index leaves,
//!    and what the index holds under the folder that the listing does not,
//!    leaves. A walk whose `fs` fell back since the last full one (and the
//!    first walk after every start) reconciles the whole home folder this way;
//!    a fall back can undo commits, so when `fs`'s generation went back, the
//!    index is written anew with its mark at `fs`'s.
//! 3. For each changed folder, everything under a child of it that no longer
//!    exists leaves: a trashed or deleted object has no row of its own, and its
//!    folder's change is how the walk learns of it.
//!
//! The mark moves only once every batch has landed, so a walk cut short is done
//! again from where it began, and never past a change that could not be read
//! now: its old entry stays and the next walk tries again. After [`MAX_TRIES`]
//! failed reads a file is given up (its entry leaves and it is reported), so one
//! file that never reads cannot hold every later change back.
//!
//! A file whose vectors llm's lease held back is one that could not be read now,
//! with no try counted: its old entry stays, no chunk of it goes in without its
//! vector, and the mark stays below it. Everything else the walk does, the
//! removals of trashed, deleted and moved-out files above all, still lands.

use super::{BATCH_FILES, BATCH_TEXT, MAX_REFUSED, Search, entry_records};
use crate::{Changed, Files, Models, Store};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use semindex::format::{MAX_BATCH, frame_len};
use semindex::index::MAX_FILE;
use semindex::scope::{self, HOME};
use semindex::{Estimate, Index, Record};

/// Failed reads of one file before it is given up.
pub const MAX_TRIES: u32 = 3;
/// Folders whose listed paths are kept; past it the list starts again, so a
/// folder may be listed once more than it needs to be, never less.
const MAX_FOLDERS: usize = 4096;

/// What a walk did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Walked {
    /// The changes were indexed: the generation the index is now complete up to.
    Indexed {
        files: usize,
        removed: usize,
        /// Files not indexed: outside the scope, too large or not text.
        skipped: usize,
        /// Changes that could not be read now: their entries are kept as they
        /// were, and the mark stays below them, so the next walk tries again.
        failed: usize,
        /// Files given up after [`MAX_TRIES`] failed reads: out of the index until
        /// they change again.
        gave_up: Vec<String>,
        /// New files left out because the index has no more room under
        /// [`crate::MAX_INDEX`]: not searchable until room is made. Their changes
        /// hold the mark, so a later walk tries them again.
        unindexed: usize,
        /// This walk is the first to find the index full since it last was not:
        /// the one to say so.
        say_full: bool,
        generation: u64,
    },
    /// The index embeds, and there is no room to map the model now: nothing was
    /// done, and the next walk tries again.
    NoRoom,
    /// The embedder's lease from llm was refused or taken back partway. The files
    /// it held back keep their old entries, with the mark below them, and the
    /// next walk does them; the rest of the walk, its removals too, landed. The
    /// generation the index is now complete up to.
    HeldBack { generation: u64 },
}

/// Why a changed file's entry could not be brought up to date now.
enum Unread {
    /// Its bytes could not be read: a try is counted.
    Failed,
    /// llm's lease held its vectors back: no try is counted.
    HeldBack,
    /// A new file the index has no room for: no try is counted.
    Full,
}

impl<F: Files, S: Store, M: Models> Search<F, S, M> {
    /// Indexes everything changed since the index's generation (see the module's
    /// docs).
    pub fn walk(&mut self, now_ns: u64) -> Result<Walked, String> {
        if let Some(embedder) = self.embedder.as_deref_mut() {
            embedder.resume();
        }
        match self.walk_once(now_ns)? {
            Walked::Indexed { generation, .. } if self.held_back() => {
                Ok(Walked::HeldBack { generation })
            }
            walked => Ok(walked),
        }
    }

    /// Whether llm's lease held the embedder back since it last resumed.
    pub(super) fn held_back(&self) -> bool {
        self.embedder.as_ref().is_some_and(|e| e.held_back())
    }

    fn walk_once(&mut self, now_ns: u64) -> Result<Walked, String> {
        if !self.lease(now_ns)? {
            return Ok(Walked::NoRoom);
        }
        let since = self.index.generation;
        let changes = self.files.changes(since)?;
        let mut walk = Walk::new(since, &self.index);
        for row in changes.rows.iter().filter(|row| is_file(row)) {
            self.file(row, &mut walk)?;
        }
        let folders: Vec<(u64, &str, u64)> = changes
            .rows
            .iter()
            .filter(|row| row.stat.kind == fsproto::Kind::Dir)
            .filter_map(|row| Some((row.stat.object, row.path.as_deref()?, row.stat.changed)))
            .filter(|(_, path, _)| scope::clean(path) && scope::within(path, HOME))
            .collect();
        let mut rescanned = false;
        // A listing cut at its limit left folders out: what changed under them is
        // not seen through them, so the whole home folder is reconciled too.
        // (At most once a [`crate::CUT_RECONCILE_NS`]: it lists and opens all of
        // home.)
        let cut_due = changes.truncated
            && self
                .cut_reconciled
                .is_none_or(|at| now_ns.saturating_sub(at) >= crate::CUT_RECONCILE_NS);
        if self.fallbacks != Some(changes.fallbacks) || cut_due {
            if cut_due {
                self.cut_reconciled = Some(now_ns);
            }
            match self.reconcile(HOME, &mut walk)? {
                true => {
                    rescanned = true;
                    self.fallbacks = Some(changes.fallbacks);
                    for &(object, path, _) in &folders {
                        self.listed(object, path);
                    }
                }
                false => walk.failed(since + 1),
            }
        }
        for &(object, folder, changed) in &folders {
            if self.folders.get(&object).map(String::as_str) == Some(folder) {
                continue;
            }
            match self.reconcile(folder, &mut walk)? {
                true => self.listed(object, folder),
                false => walk.failed(changed),
            }
        }
        for &(_, folder, changed) in &folders {
            if !self.gone_from(folder, &mut walk)? {
                walk.failed(changed);
            }
        }
        // The last batch, closed at the mark: every change at or before it is in.
        // A change that could not be read holds the mark just below it.
        let top = changes.generation.max(since);
        let mark = match walk.failed_at {
            Some(first) => first.saturating_sub(1).clamp(since, top),
            None => top,
        };
        // A mark with no records moves on in memory alone: `fs`'s generation
        // counts this agent's own appends, so writing it would be a commit that
        // the next walk sees, forever. The next batch with records writes it,
        // and a start from an older mark only looks at those changes again.
        match walk.pending.records.is_empty() {
            true => self.index.generation = mark,
            false => self.commit(walk.pending.records, mark)?,
        }
        // `fs` fell back to an earlier commit, so its generations went back: the
        // index, reconciled whole, is written anew with its mark at `fs`'s, or
        // the changes made after the fall back would be below the mark.
        if rescanned && changes.generation < self.index.generation {
            self.rewrite(changes.generation)?;
        }
        if self.index.header.embedder.is_some() {
            self.used_ns = now_ns;
        }
        self.full = walk.unindexed > 0;
        let say_full = self.full && !self.said_full;
        self.said_full = self.full;
        Ok(Walked::Indexed {
            files: walk.done.files,
            removed: walk.done.removed,
            skipped: walk.done.skipped,
            failed: walk.done.failed,
            gave_up: walk.gave_up,
            unindexed: walk.unindexed,
            say_full,
            generation: self.index.generation,
        })
    }

    /// Folder `object` is at `path`, listed whole.
    fn listed(&mut self, object: u64, path: &str) {
        if self.folders.len() >= MAX_FOLDERS {
            self.folders.clear();
        }
        self.folders.insert(object, String::from(path));
    }

    /// Adds one file's records, `text` bytes of text behind them, to the batch,
    /// committing the batch first if they would not fit.
    fn push(&mut self, walk: &mut Walk, records: Vec<Record>, text: u64) -> Result<(), String> {
        if walk.pending.full(records.len()) {
            self.flush(walk)?;
        }
        walk.pending.add(records, text);
        Ok(())
    }

    /// Writes the index file anew, once a walk, when anything was appended since
    /// it was last written whole: a replaced or removed file leaves dead records
    /// in the room a new file needs, and how many is not known. Whether it was.
    fn rewritten_for_room(&mut self, walk: &mut Walk) -> Result<bool, String> {
        if walk.rewritten || self.stored <= self.compacted {
            return Ok(false);
        }
        walk.rewritten = true;
        if !walk.pending.records.is_empty() {
            self.flush(walk)?;
        }
        Ok(self.rewrite(self.index.generation).is_ok())
    }

    /// Commits the batch so far and starts the next.
    fn flush(&mut self, walk: &mut Walk) -> Result<(), String> {
        self.commit(core::mem::take(&mut walk.pending.records), walk.since)?;
        // Another batch follows: a writer waiting on `fs` gets in first.
        self.store.gap();
        walk.pending = Pending::new(&self.index);
        Ok(())
    }

    /// Brings one changed file's entry up to date: whether it could be read (a
    /// file given up counts as read, so the mark may pass it).
    fn file(&mut self, row: &Changed, walk: &mut Walk) -> Result<bool, String> {
        let object = row.stat.object;
        walk.seen.insert(object);
        // Held below the mark by another file, it is listed again as the entry
        // the index holds is (the generation, size and time `reconcile` takes
        // for the same file): nothing to read.
        let current = self.index.file(object).is_some_and(|entry| {
            entry.generation == row.stat.changed
                && entry.length == row.stat.size
                && entry.modified_ns == row.stat.mtime
                && Some(&entry.path) == row.path.as_ref()
        });
        if current && !walk.pending.records.iter().any(|r| touches(r, object)) {
            return Ok(true);
        }
        // Before the file is read: what is built from it, and what the batch
        // holds already, stay within the batch's share of text.
        if walk.pending.over_text(row.stat.size) {
            self.flush(walk)?;
        }
        let mut built = self.file_records(row, &walk.pending, &mut walk.done);
        // No room may be dead records: written anew once a walk, the file is
        // as large as what is live, and the file is tried again.
        if matches!(built, Err(Unread::Full)) && self.rewritten_for_room(walk)? {
            built = self.file_records(row, &walk.pending, &mut walk.done);
        }
        let (records, read) = match built {
            Ok(built) => {
                self.tries.remove(&object);
                built
            }
            Err(Unread::Full) => {
                walk.failed(row.stat.changed);
                walk.unindexed += 1;
                return Ok(false);
            }
            Err(Unread::HeldBack) => {
                walk.failed(row.stat.changed);
                return Ok(false);
            }
            Err(Unread::Failed) => {
                let tries = self.tries.entry(object).or_default();
                *tries += 1;
                if *tries < MAX_TRIES {
                    walk.failed(row.stat.changed);
                    return Ok(false);
                }
                self.tries.remove(&object);
                walk.gave_up.push(row.path.clone().unwrap_or_default());
                let records = match walk.pending.indexed(object) {
                    true => {
                        walk.done.removed += 1;
                        Vec::from([Record::Remove { object }])
                    }
                    false => Vec::new(),
                };
                (records, 0)
            }
        };
        self.push(walk, records, read)?;
        // What was read, not what was listed, counts: a file may have grown
        // since. The batch that passed its share goes now.
        if walk.pending.text > BATCH_TEXT {
            self.flush(walk)?;
        }
        Ok(true)
    }

    /// Lists `folder` and brings what the index holds under it in line with what
    /// is there: whether all of it could be read.
    fn reconcile(&mut self, folder: &str, walk: &mut Walk) -> Result<bool, String> {
        let Ok(listed) = self.files.files_under(folder) else {
            return Ok(false);
        };
        let mut read_all = true;
        let mut present = BTreeSet::new();
        let mut folders = Vec::new();
        for row in &listed {
            let object = row.stat.object;
            let Some(path) = row.path.as_deref() else {
                continue;
            };
            if !is_file(row) {
                folders.push((object, path));
                continue;
            }
            present.insert(object);
            if walk.seen.contains(&object) {
                continue;
            }
            // Indexed as this walk has left it so far, with the entry the index
            // holds for a re-key.
            let entry = self
                .index
                .file(object)
                .filter(|_| walk.pending.indexed(object));
            let records = match (self.scope.check(path), entry) {
                (Err(_), None) => continue,
                (Err(_), Some(_)) => {
                    walk.seen.insert(object);
                    walk.done.removed += 1;
                    Vec::from([Record::Remove { object }])
                }
                // The very version indexed: after a fall back a file's generation
                // may go back, and an older one is not the one indexed; and one
                // may come again for another write (kaifs counts from the
                // generation it mounted at), so the file's size and time must
                // be the indexed ones too.
                (Ok(()), Some(entry))
                    if entry.generation == row.stat.changed
                        && entry.length == row.stat.size
                        && entry.modified_ns == row.stat.mtime =>
                {
                    walk.seen.insert(object);
                    if walk.pending.path_of(object) == Some(path) {
                        continue;
                    }
                    let mut records = walk.pending.make_room(path, object);
                    records.extend(entry_records(entry, path));
                    records
                }
                (Ok(()), _) => {
                    read_all &= self.file(row, walk)?;
                    continue;
                }
            };
            self.push(walk, records, row.stat.size)?;
        }
        // What the index holds under the folder and the folder does not.
        let gone: Vec<u64> = walk
            .pending
            .beneath(folder)
            .map(|(_, object)| object)
            .filter(|object| !present.contains(object))
            .collect();
        for object in gone {
            walk.done.removed += 1;
            self.push(walk, Vec::from([Record::Remove { object }]), 0)?;
        }
        if read_all {
            for (object, path) in folders {
                self.listed(object, path);
            }
        }
        Ok(read_all)
    }

    /// Everything indexed under a child of `folder` that no longer exists leaves:
    /// whether every child could be looked at.
    fn gone_from(&mut self, folder: &str, walk: &mut Walk) -> Result<bool, String> {
        let children: BTreeSet<String> = walk
            .pending
            .beneath(folder)
            .filter_map(|(path, _)| child(folder, path))
            .collect();
        let mut looked = true;
        for child in children {
            match self.files.present(&child) {
                Ok(true) => {}
                Ok(false) => {
                    let gone: Vec<u64> = walk
                        .pending
                        .at_or_beneath(&child)
                        .map(|(_, object)| object)
                        .collect();
                    for object in gone {
                        walk.done.removed += 1;
                        self.push(walk, Vec::from([Record::Remove { object }]), 0)?;
                    }
                }
                Err(_) => looked = false,
            }
        }
        Ok(looked)
    }

    /// The records that bring one changed file's entry up to date, or `Err` when
    /// its bytes could not be read or its vectors were held back: its entry is
    /// then kept as it is.
    fn file_records(
        &mut self,
        row: &Changed,
        pending: &Pending,
        done: &mut Done,
    ) -> Result<(Vec<Record>, u64), Unread> {
        let object = row.stat.object;
        let indexed = pending.indexed(object);
        let remove = |done: &mut Done| match indexed {
            true => {
                done.removed += 1;
                Vec::from([Record::Remove { object }])
            }
            false => Vec::new(),
        };
        let Some(path) = &row.path else {
            return Ok((remove(done), 0));
        };
        if self.scope.check(path).is_err() || row.stat.size > MAX_FILE {
            done.skipped += 1;
            return Ok((remove(done), 0));
        }
        // A file the index does not hold waits for room, unread when there is
        // none: the index file stays under [`crate::MAX_INDEX`], and the index
        // in memory, about three times it, with it.
        if !indexed {
            if !self.room_for(pending.encoded, 0) {
                return Err(Unread::Full);
            }
            // Read, built and refused before, and not changed since: it waits for
            // as much room as it needed, not read again to find that out.
            let refused = self.refused.get(&object);
            if refused.is_some_and(|&(changed, needed)| {
                changed == row.stat.changed && !self.room_for(pending.encoded, needed)
            }) {
                return Err(Unread::Full);
            }
        }
        let Ok(bytes) = self.files.read(path, MAX_FILE) else {
            done.failed += 1;
            return Err(Unread::Failed);
        };
        let prepared = semindex::prepare(
            &self.scope,
            path,
            object,
            row.stat.changed,
            row.stat.mtime,
            &bytes,
            &Estimate,
            self.embedder.as_deref_mut(),
        );
        if self.held_back() {
            done.failed += 1;
            return Err(Unread::HeldBack);
        }
        let Ok(prepared) = prepared else {
            done.skipped += 1;
            return Ok((remove(done), 0));
        };
        if !indexed {
            let add: usize = prepared.records.iter().map(frame_len).sum();
            if !self.room_for(pending.encoded, add) {
                if self.refused.len() >= MAX_REFUSED {
                    self.refused.clear();
                }
                self.refused.insert(object, (row.stat.changed, add));
                return Err(Unread::Full);
            }
            self.refused.remove(&object);
        }
        done.files += 1;
        let mut records = pending.make_room(path, object);
        records.extend(prepared.records);
        Ok((records, bytes.len() as u64))
    }
}

/// What a walk counted.
#[derive(Default)]
struct Done {
    files: usize,
    removed: usize,
    skipped: usize,
    failed: usize,
}

/// A walk in progress: where it began, what it did, the batch being built, the
/// objects it has dealt with, and the earliest change it could not read.
struct Walk {
    since: u64,
    done: Done,
    pending: Pending,
    seen: BTreeSet<u64>,
    gave_up: Vec<String>,
    /// New files left out for want of room.
    unindexed: usize,
    /// The index file was written anew to make room.
    rewritten: bool,
    failed_at: Option<u64>,
}

impl Walk {
    fn new(since: u64, index: &Index) -> Self {
        Self {
            since,
            done: Done::default(),
            pending: Pending::new(index),
            seen: BTreeSet::new(),
            gave_up: Vec::new(),
            unindexed: 0,
            rewritten: false,
            failed_at: None,
        }
    }

    fn failed(&mut self, changed: u64) {
        self.failed_at = Some(self.failed_at.map_or(changed, |at| at.min(changed)));
    }
}

/// Whether `record` is about file `object`.
fn touches(record: &Record, object: u64) -> bool {
    match record {
        Record::File { object: o, .. }
        | Record::Chunk { object: o, .. }
        | Record::Remove { object: o } => *o == object,
    }
}

fn is_file(row: &Changed) -> bool {
    row.stat.kind == fsproto::Kind::File
}

/// `path`'s child of `folder`: `/home/user/a` for `/home/user/a/b/c.txt` under
/// `/home/user`; `None` for `folder` itself or a path not under it.
fn child(folder: &str, path: &str) -> Option<String> {
    let rest = path.strip_prefix(folder)?.strip_prefix('/')?;
    let name = rest.split('/').next()?;
    Some(format!("{folder}/{name}"))
}

/// A batch being built, and which path each object holds once it lands.
struct Pending {
    records: Vec<Record>,
    files: usize,
    /// Bytes of text the batch's files had, as read.
    text: u64,
    /// Bytes its records take in the index file.
    encoded: usize,
    /// Each path's object, as the index holds them with this batch applied.
    paths: BTreeMap<String, u64>,
    /// Objects the index holds, with this batch applied.
    objects: BTreeSet<u64>,
}

impl Pending {
    fn new(index: &Index) -> Self {
        Self {
            records: Vec::new(),
            files: 0,
            text: 0,
            encoded: 0,
            paths: index.files().map(|f| (f.path.clone(), f.object)).collect(),
            objects: index.files().map(|f| f.object).collect(),
        }
    }

    fn indexed(&self, object: u64) -> bool {
        self.objects.contains(&object)
    }

    /// The `Remove` of another file holding `path`, before `object` takes it (the
    /// old one deleted, a new one made in its place): one path is one file.
    fn make_room(&self, path: &str, object: u64) -> Vec<Record> {
        match self.paths.get(path) {
            Some(&holder) if holder != object => Vec::from([Record::Remove { object: holder }]),
            _ => Vec::new(),
        }
    }

    /// The indexed paths under `folder`, not `folder` itself, with their objects.
    fn beneath<'a>(&'a self, folder: &'a str) -> impl Iterator<Item = (&'a str, u64)> + 'a {
        self.paths
            .iter()
            .filter(move |(path, _)| path.as_str() != folder && scope::within(path, folder))
            .map(|(path, object)| (path.as_str(), *object))
    }

    /// The indexed paths at `path` or under it, with their objects.
    fn at_or_beneath<'a>(&'a self, path: &'a str) -> impl Iterator<Item = (&'a str, u64)> + 'a {
        self.paths
            .iter()
            .filter(move |(held, _)| scope::within(held, path))
            .map(|(held, object)| (held.as_str(), *object))
    }

    fn path_of(&self, object: u64) -> Option<&str> {
        self.paths
            .iter()
            .find(|(_, held)| **held == object)
            .map(|(path, _)| path.as_str())
    }

    /// Whether one more file of `frames` records would not fit this batch.
    fn full(&self, frames: usize) -> bool {
        self.files > 0 && (self.files >= BATCH_FILES || self.records.len() + frames >= MAX_BATCH)
    }

    /// Whether a file of `size` bytes would take the batch past [`BATCH_TEXT`] of
    /// text: one file alone is a batch however large.
    fn over_text(&self, size: u64) -> bool {
        self.files > 0 && self.text + size > BATCH_TEXT
    }

    fn add(&mut self, records: Vec<Record>, text: u64) {
        for record in &records {
            match record {
                Record::File { object, path, .. } => {
                    self.paths.retain(|_, held| held != object);
                    self.paths.insert(path.clone(), *object);
                    self.objects.insert(*object);
                }
                Record::Remove { object } => {
                    self.paths.retain(|_, held| held != object);
                    self.objects.remove(object);
                }
                Record::Chunk { .. } => {}
            }
        }
        self.encoded += records.iter().map(frame_len).sum::<usize>();
        if !records.is_empty() {
            self.files += 1;
            self.text += text;
        }
        self.records.extend(records);
    }
}
