//! [`Search`]: the index, opened from its file, walked forward through
//! `changes(since)` ([`walk`]), and queried.

mod walk;

pub use walk::{MAX_TRIES, Walked};

use crate::text::{self, Reply, Request};
use crate::{Access, Files, Models, Store};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use semindex::format::MAX_BATCH;
use semindex::index::FileEntry;
use semindex::search::MAX_HITS;
use semindex::{Embedder, Header, Index, Query, Record, Refused, Scope};

/// Most files in one batch: each batch is one kaifs transaction, and a crash loses
/// at most one.
pub const BATCH_FILES: usize = 16;
/// Most bytes of file text one batch is built from. A batch holds each file's
/// records in memory (about 18 times its text: a term is a string of its own),
/// and the files are bounded by count and frames, not bytes: 16 files of
/// [`semindex::index::MAX_FILE`] were a gigabyte. A file larger than this is a
/// batch of its own.
pub const BATCH_TEXT: u64 = 4 << 20;
/// Bytes at which writing the index anew closes a batch and starts the next.
pub const REWRITE_BATCH: usize = 256 << 10;
/// Most files whose refusal for want of room is remembered: past it they are
/// forgotten, and each is read again to find out.
pub const MAX_REFUSED: usize = 4096;
/// How many hits a query checks through the caller's `Dir` for each result
/// its limit takes, before it stops and says some were not checked: a long
/// stale tail is not walked.
pub const CHECKS: usize = 4;
/// The most of the index file the OS half reads back: past it the file is not
/// read, and every start rebuilds. The OS half's own cap is this.
pub const MAX_INDEX: usize = 8 << 20;
/// The index file's length past which a commit may be followed by writing it
/// anew from the entries it holds: half the cap.
pub const COMPACT_AT: usize = MAX_INDEX / 2;
/// Room kept under [`MAX_INDEX`]: a file within this of it is written anew
/// whenever that frees as much, whatever it last came to.
pub const CAP_SLACK: usize = 1 << 20;
/// How long a cut listing waits between reconciles of the whole home folder.
pub const CUT_RECONCILE_NS: u64 = 60 * 1_000_000_000;
/// How long the embedding model stays mapped unused: 5 minutes (ADR 0013 question
/// 2's default).
pub const IDLE_NS: u64 = 5 * 60 * 1_000_000_000;

/// What opening the index file found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Opened {
    /// There was none: a new one was written.
    New,
    /// It was read; `torn` when a batch a crash cut short was cut off its end.
    Read { torn: bool },
    /// It was of another format or embedder, or did not hold: a new one replaced it.
    Rebuilt(Refused),
}

/// The `search` service's state.
pub struct Search<F, S, M> {
    files: F,
    store: S,
    models: M,
    scope: Scope,
    index: Index,
    embedder: Option<Box<dyn Embedder>>,
    /// When the model was last used, for [`Search::idle`].
    used_ns: u64,
    /// Each folder's path as last listed whole: a changed folder still at its
    /// path was not moved, and is not listed again.
    folders: BTreeMap<u64, String>,
    /// Reads that failed, by object: after [`MAX_TRIES`] the file is given up.
    tries: BTreeMap<u64, u32>,
    /// `fs`'s fallback count at the last full reconcile; `None` before the first,
    /// which every start does.
    fallbacks: Option<u64>,
    /// The index file's length as this process knows it: read, appended or
    /// written.
    stored: usize,
    /// What the file came to when it was last written anew, so an index that is
    /// itself large is not written anew at every batch.
    compacted: usize,
    /// [`COMPACT_AT`], [`MAX_INDEX`] and [`CAP_SLACK`], fields so a test can lower them.
    pub(crate) compact_at: usize,
    pub(crate) read_cap: usize,
    pub(crate) cap_slack: usize,
    /// When a cut listing last had the whole home folder reconciled.
    pub(crate) cut_reconciled: Option<u64>,
    /// The last walk left new files out of the index for want of room under
    /// [`MAX_INDEX`] ([`Search::full`]).
    full: bool,
    /// New files refused for want of room, by object: the change that was read
    /// and the bytes its records would take. Not read again until the room is
    /// as large as that, or the file has changed ([`MAX_REFUSED`]).
    pub(crate) refused: BTreeMap<u64, (u64, usize)>,
    /// The walk that found the index full has said so, and it has not been
    /// less than full since.
    said_full: bool,
}

impl<F: Files, S: Store, M: Models> Search<F, S, M> {
    /// Opens the index in `store` for the model `models` names, rebuilding it when
    /// it cannot be read as one.
    pub fn open(files: F, store: S, models: M, scope: Scope) -> Result<(Self, Opened), String> {
        let header = Header {
            embedder: models.id(),
        };
        let mut search = Self {
            files,
            store,
            models,
            scope,
            index: Index::new(header),
            embedder: None,
            used_ns: 0,
            folders: BTreeMap::new(),
            tries: BTreeMap::new(),
            fallbacks: None,
            stored: 0,
            compacted: 0,
            compact_at: COMPACT_AT,
            read_cap: MAX_INDEX,
            cap_slack: CAP_SLACK,
            cut_reconciled: None,
            full: false,
            refused: BTreeMap::new(),
            said_full: false,
        };
        let opened = search.load()?;
        Ok((search, opened))
    }

    pub fn index(&self) -> &Index {
        &self.index
    }

    /// Whether the last walk left new files out for want of room: the index is
    /// as large as it may be, and some files are not searchable.
    pub fn full(&self) -> bool {
        self.full
    }

    /// Whether `add` more bytes in the file would stay under [`MAX_INDEX`] with
    /// [`CAP_SLACK`] to spare, `pending` bytes of a batch not yet appended
    /// counted. A file larger than the cap is then never read back whole, and the
    /// index in memory (about three times its file) stays bounded.
    pub(crate) fn room_for(&self, pending: usize, add: usize) -> bool {
        let limit = self.read_cap.saturating_sub(self.cap_slack);
        self.stored.saturating_add(pending).saturating_add(add) <= limit
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    pub fn store_mut(&mut self) -> &mut S {
        &mut self.store
    }

    pub fn files_mut(&mut self) -> &mut F {
        &mut self.files
    }

    pub fn models_mut(&mut self) -> &mut M {
        &mut self.models
    }

    /// Whether the embedding model is mapped.
    pub fn holds_model(&self) -> bool {
        self.embedder.is_some()
    }

    /// Reads the index file, or writes a new one.
    fn load(&mut self) -> Result<Opened, String> {
        let want = self.index.header.clone();
        let bytes = self.store.load()?;
        let read = match bytes.is_empty() {
            true => None,
            false => Some(semindex::open(&bytes, &want)),
        };
        match read {
            Some(Ok(opened)) => {
                if opened.torn {
                    self.store.truncate(opened.committed)?;
                }
                self.index = opened.index;
                self.stored = opened.committed;
                // Dead records and all: what it holds live is not known until it
                // is written whole, so it is written at the first batch past the
                // threshold, never later for having started large.
                self.compacted = 0;
                Ok(Opened::Read { torn: opened.torn })
            }
            Some(Err(why)) => {
                self.fresh(want)?;
                Ok(Opened::Rebuilt(why))
            }
            None => {
                self.fresh(want)?;
                Ok(Opened::New)
            }
        }
    }

    fn fresh(&mut self, header: Header) -> Result<(), String> {
        let bytes = semindex::fresh(&header).map_err(|why| String::from(why.why()))?;
        self.store.replace(&bytes)?;
        self.stored = bytes.len();
        self.compacted = bytes.len();
        self.index = Index::new(header);
        Ok(())
    }

    /// Maps the model if the index embeds and it is not mapped: whether it may be
    /// used now. With no room, it is not mapped.
    fn lease(&mut self, now_ns: u64) -> Result<bool, String> {
        let Some(want) = &self.index.header.embedder else {
            return Ok(true);
        };
        if self.embedder.is_none() {
            if !self.models.room() {
                return Ok(false);
            }
            let model = self.models.load()?;
            if model.id() != *want {
                return Err(String::from(
                    "the model mapped is not the one the index was made with",
                ));
            }
            self.embedder = Some(model);
        }
        self.used_ns = now_ns;
        Ok(true)
    }

    /// Unmaps the model once it has gone [`IDLE_NS`] unused: whether it was.
    pub fn idle(&mut self, now_ns: u64) -> bool {
        let idle = self.embedder.is_some() && now_ns.saturating_sub(self.used_ns) >= IDLE_NS;
        if idle {
            self.embedder = None;
        }
        idle
    }

    /// Appends `records` as one batch closed at `generation`, then applies them.
    /// Records that the index would not take are a bug; the index is then read
    /// back from its file, which rebuilds it if it does not hold.
    fn commit(&mut self, records: Vec<Record>, generation: u64) -> Result<(), String> {
        let mut batch = semindex::Batch::new();
        for record in &records {
            batch.push(record).map_err(|why| String::from(why.why()))?;
        }
        let bytes = batch.commit(generation);
        self.store.append(&bytes)?;
        self.stored += bytes.len();
        for record in records {
            if let Err(why) = self.index.apply(record) {
                self.load()?;
                return Err(format!("the index did not take a batch: {why}"));
            }
        }
        self.index.generation = generation;
        self.compact();
        Ok(())
    }

    /// Writes the file anew when appends have made it past [`COMPACT_AT`] and
    /// twice what it came to when last written whole, or within [`CAP_SLACK`] of
    /// [`MAX_INDEX`] with that much to free. The batch is already
    /// committed: a rewrite that fails leaves the file as it was, and is tried
    /// at the next batch.
    fn compact(&mut self) {
        let doubled = self.stored > self.compacted.saturating_mul(2);
        // Near the cap a restart would rebuild everything: written anew when that
        // frees a slack's worth, even if the index is itself over half of it.
        let near_cap = self.stored > self.read_cap.saturating_sub(self.cap_slack)
            && self.stored > self.compacted.saturating_add(self.cap_slack);
        if self.stored > self.compact_at && (doubled || near_cap) {
            let _ = self.rewrite(self.index.generation);
        }
    }

    /// Writes the index file anew from the entries it holds, closed at
    /// `generation`: the one way its mark goes back, after `fs` fell back to an
    /// earlier commit. Nothing is read or embedded again.
    pub(crate) fn rewrite(&mut self, generation: u64) -> Result<(), String> {
        let why = |why: Refused| String::from(why.why());
        let mut bytes = semindex::fresh(&self.index.header).map_err(why)?;
        // About the size of the file it replaces, reserved once: growing it
        // would hold the old buffer and the new together.
        bytes.reserve(
            self.stored
                .min(self.read_cap.saturating_add(self.cap_slack)),
        );
        // Each record is cloned as it is written, and a batch closes at
        // [`REWRITE_BATCH`] bytes: what is held beside the new file is one batch,
        // not the index again.
        let mut batch = semindex::Batch::new();
        for entry in self.index.files() {
            let object = entry.object;
            let file = Record::File {
                object,
                path: entry.path.clone(),
                generation: entry.generation,
                modified_ns: entry.modified_ns,
                length: entry.length,
            };
            let chunks = entry.chunks.iter().map(|chunk| Record::Chunk {
                object,
                chunk: chunk.clone(),
            });
            for record in core::iter::once(file).chain(chunks) {
                if batch.len() + 1 >= MAX_BATCH || batch.size() >= REWRITE_BATCH {
                    bytes.extend(core::mem::take(&mut batch).commit(generation));
                }
                batch.push(&record).map_err(why)?;
            }
        }
        bytes.extend(batch.commit(generation));
        self.store.replace(&bytes)?;
        self.stored = bytes.len();
        self.compacted = bytes.len();
        self.index.generation = generation;
        Ok(())
    }

    /// Answers one request with one reply, both as [`text`]. Only the files the
    /// caller's `Dir` may read are searched: one it may not read is never
    /// returned, takes no place under the limit, and plays no part in any score.
    pub fn query(&mut self, request: &str, now_ns: u64, access: &mut dyn Access) -> String {
        let Some(request) = Request::parse(request) else {
            return Reply::Err(String::from("not a search 1 request")).encode();
        };
        // The model embeds the query if it can be mapped and llm leases it the
        // tokens; else it is by keyword. Each query asks for its own lease.
        if let Err(why) = self.lease(now_ns) {
            return Reply::Err(why).encode();
        }
        if let Some(embedder) = self.embedder.as_deref_mut() {
            embedder.resume();
        }
        let query = Query {
            text: &request.query,
            since_ns: request.since_ns,
            folder: request.folder.as_deref(),
            limit: request.limit.unwrap_or(MAX_HITS),
        };
        // Only what the caller may read is ranked: a file it may not read takes
        // no place among the results and no part in any score. The index is
        // filtered as it is read, never copied.
        let found = semindex::search::ranked(
            &self.index,
            &self.scope,
            &query,
            self.embedder.as_deref_mut(),
            &mut |path| access.may_read(path),
        );
        let ranked = match found {
            Ok(hits) => hits,
            Err(why) => return Reply::Err(String::from(why.why())).encode(),
        };
        // Each hit, best first, is checked through the caller's `Dir` as the
        // file the index holds at its path, while the limit fills; past
        // [`CHECKS`] checks a result the limit would take, the rest are not
        // checked, and the reply says so.
        let limit = semindex::search::limit(&query);
        let mut hits = Vec::new();
        let mut unchecked = false;
        for (checks, hit) in ranked.iter().enumerate() {
            if hits.len() == limit {
                break;
            }
            if checks == CHECKS * limit {
                unchecked = true;
                break;
            }
            if let Some(path) = access.shown(&hit.path)
                && access.reaches(&hit.path, hit.object)
            {
                hits.push(text::Hit::of(hit, path));
            }
        }
        let keyword = self.keyword_only();
        // At most one message: hits go from the end until it fits, and the
        // reply says some were not shown.
        loop {
            let reply = match (unchecked, keyword) {
                (true, keyword) => Reply::Unchecked {
                    hits: hits.clone(),
                    keyword,
                },
                (false, true) => Reply::Keyword(hits.clone()),
                (false, false) => Reply::Hits(hits.clone()),
            }
            .encode();
            if reply.len() <= text::MAX_REPLY || hits.pop().is_none() {
                return reply;
            }
            unchecked = true;
        }
    }

    /// Whether search is by keyword alone now: the index has no embedder (none
    /// is on the disk), its model is not mapped (no room for it), or llm's lease
    /// held it back.
    pub fn keyword_only(&self) -> bool {
        self.index.header.embedder.is_none() || self.embedder.is_none() || self.held_back()
    }

    /// One line for `status`: how the index searches, what it holds, the
    /// generation it is complete up to, and whether the model is mapped:
    /// `ok keyword-only files 3 chunks 5 generation 12 model none`, or
    /// `ok embedder <name> ... model mapped` (or `unmapped`, or `held-back`
    /// when llm's lease held it back since it last resumed).
    pub fn status(&self) -> String {
        let (how, model) = match &self.index.header.embedder {
            None => (String::from("keyword-only"), "none"),
            Some(id) => (
                format!("embedder {}", id.name),
                match (self.embedder.is_some(), self.held_back()) {
                    (true, true) => "held-back",
                    (true, false) => "mapped",
                    (false, _) => "unmapped",
                },
            ),
        };
        let full = match self.full {
            true => "; the index is full and some files are not searchable",
            false => "",
        };
        format!(
            "ok {how} files {} chunks {} generation {} model {model}{full}",
            self.index.files().count(),
            self.index.chunks(),
            self.index.generation
        )
    }
}

/// An indexed file's records at `path`, with the chunks it has: what a move
/// re-keys, with nothing read or embedded again.
fn entry_records(entry: &FileEntry, path: &str) -> Vec<Record> {
    let object = entry.object;
    let mut records = Vec::from([Record::File {
        object,
        path: String::from(path),
        generation: entry.generation,
        modified_ns: entry.modified_ns,
        length: entry.length,
    }]);
    records.extend(entry.chunks.iter().map(|chunk| Record::Chunk {
        object,
        chunk: chunk.clone(),
    }));
    records
}
