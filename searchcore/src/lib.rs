//! The `search` service's loop (ADR 0013 section 4), with no OS in it. The OS half
//! (`user/src/bin/search`, the built-in agent `index`) supplies four parts behind
//! traits, and this crate decides everything else:
//!
//! - [`Files`]: what changed in `/home/user` since a generation, from kaifs's
//!   `changes(since)`, each changed object with the path it now has, and a file's
//!   bytes.
//! - [`Store`]: the index file on the `index` volume, `kai-index 1`. Each append is
//!   one kaifs transaction.
//! - [`Models`]: the embedding model, which takes 639 MB while it is mapped: whether
//!   there is room for it, and mapping it.
//! - [`Access`]: the caller's own `Dir`, asked about each result's path before the
//!   result is returned ([`access::Rooted`]; each hit checked again through the
//!   `Dir` itself with [`access::recheck`]).
//!
//! What [`Search`] does with them:
//!
//! - **Open.** The index file is read with `semindex::open`. A torn tail is cut off
//!   and found again by the next walk; a file of another format or another embedder
//!   is rebuilt, never read ([`Opened`]).
//! - **Walk.** Every file `changes(since)` reports is read and indexed, in batches of
//!   at most [`BATCH_FILES`] files. A batch commits whole or not at all. Only the
//!   walk's last batch moves the index's generation mark on, so a crash in any batch
//!   leaves the mark where the walk began, and the next walk does those files again.
//!   Indexing a file again replaces it, so doing it twice is harmless. A changed
//!   folder with nothing indexed under it is listed, so a moved folder's files are
//!   re-keyed to their new paths without being read again; and for every changed
//!   folder, the indexed files under a child of it that no longer exists leave.
//!   A file that cannot be read now keeps its old entry, and the mark stays below
//!   its change, so the next walk tries it again.
//! - **Model.** A walk that would embed waits while there is no room for the model
//!   ([`Walked::NoRoom`]): indexing never pushes out the person's own requests. The
//!   model is dropped after [`IDLE_NS`] unused ([`Search::idle`]). It embeds only
//!   under llm's lease ([`Leased`]); one refused or taken back holds back the
//!   files that need vectors, with their old entries kept and the mark below
//!   them, while the walk's removals still land ([`Walked::HeldBack`]).
//! - **Status.** [`Search::status`] says whether search is by keyword alone (no
//!   embedder on the disk), and replies found that way say so.
//! - **Query.** One request text in, one reply text out ([`text`]). Results come
//!   from `semindex::search` over the files the caller's `Dir` may read and no
//!   others: a file it may not read is never returned, takes no place under the
//!   limit, and plays no part in any score.
//!
//! - **Compaction.** The index file only grows by appends, and a file saved again
//!   leaves its old records behind. Past [`COMPACT_AT`] bytes, and twice what the
//!   last compaction left, it is written anew from the entries it holds, so the
//!   OS half's cap on the file read back is not reached by re-saves.
//!
//! The index is derived data: losing it loses nothing but time.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod access;
pub mod leased;
pub mod pinning;
mod search;
pub mod text;

#[cfg(test)]
mod tests;

pub use leased::{Lease, Leased};
pub use search::{
    BATCH_FILES, BATCH_TEXT, CAP_SLACK, COMPACT_AT, CUT_RECONCILE_NS, IDLE_NS, MAX_INDEX,
    MAX_TRIES, Opened, REWRITE_BATCH, Search, Walked,
};

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use semindex::{Embedder, EmbedderId};

/// One object `changes(since)` reported, or a folder listed: its stat, as kaifs's
/// `Reply::Changes` row gives it, and its path now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Changed {
    pub stat: fsproto::Stat,
    /// Its absolute path now, or `None` when it is no longer under `/home/user`:
    /// it leaves the index.
    pub path: Option<String>,
}

/// What changed since a generation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// Every committed object changed after the generation asked about, files
    /// and folders, the home folder itself among them, with its path: a file
    /// trashed straight from it changes only the home folder. `fs` answers at most 64 rows a page, in `(changed, object)`
    /// order; the OS half pages with `ChangesSince { since, after }` until `more`
    /// is false (#1148). A trashed, deleted or moved-out object is in no row: the
    /// home folder's handle no longer sees it, and the change to its folder is
    /// how the walk learns of it.
    pub rows: Vec<Changed>,
    /// The committed generation this answer is complete up to (the last page's
    /// `upto`): the next walk starts here. After a fall back it may be lower
    /// than the one asked about.
    pub generation: u64,
    /// The disk's fall-back count, kept in every superblock and never repeated
    /// (#1148): a fall back mount can undo commits already indexed, so when it is
    /// not what the last full reconcile saw, the walk reconciles the whole home
    /// folder and the index's mark follows `fs`'s back.
    pub fallbacks: u64,
    /// The listing that gave the rows their paths stopped at its limit: an
    /// object past it has no path, and a change under a folder past it is not
    /// seen through that folder. The walk then reconciles the whole home
    /// folder, which leaves out what the limit does.
    pub truncated: bool,
}

/// The files of `/home/user`, as the `index` agent's `Dir` sees them. An `Err` is
/// a failure to read now: what it was about is kept and tried again.
pub trait Files {
    fn changes(&mut self, since: u64) -> Result<Changes, String>;
    /// The bytes of the file at `path`, at most `max` of them; more is an error.
    fn read(&mut self, path: &str, max: u64) -> Result<Vec<u8>, String>;
    /// Every file and folder under `folder`, at any depth, with its stat and
    /// path: a folder moved in is listed so its files are re-keyed to their new
    /// paths, and a fallback lists the whole home folder.
    fn files_under(&mut self, folder: &str) -> Result<Vec<Changed>, String>;
    /// Whether anything, file or folder, is at `path` now.
    fn present(&mut self, path: &str) -> Result<bool, String>;
}

/// The index file on the `index` volume.
pub trait Store {
    /// The whole file, or nothing when there is none yet.
    fn load(&mut self) -> Result<Vec<u8>, String>;
    /// Cuts the file to `len` bytes: a torn tail goes.
    fn truncate(&mut self, len: usize) -> Result<(), String>;
    /// Appends `bytes` in one transaction: all of them land, or none.
    fn append(&mut self, bytes: &[u8]) -> Result<(), String>;
    /// A pause the walk makes after a batch it committed when another may
    /// follow at once, so a caller whose own action waits on `fs` (it asks
    /// again every [`fsproto::busy::WAIT_MS`]) finds the volume free and gets in
    /// between two of them, not only after the whole walk. Nothing by default.
    fn gap(&mut self) {}
    /// Replaces the whole file with `bytes`: a rebuild.
    fn replace(&mut self, bytes: &[u8]) -> Result<(), String>;
}

/// The embedding model.
pub trait Models {
    /// The model the index's vectors should come from, read from its pin without
    /// mapping it; `None` for an index searched by keyword alone.
    fn id(&self) -> Option<EmbedderId>;
    /// Whether there is room to map the model now, beside the person's own.
    fn room(&self) -> bool;
    /// Maps the model. It is unmapped when the box is dropped.
    fn load(&mut self) -> Result<Box<dyn Embedder>, String>;
}

/// The caller's own `Dir`.
pub trait Access {
    /// Whether it may read `path`: the cheap filter every file in the index
    /// passes before ranking, by path alone.
    fn may_read(&mut self, path: &str) -> bool;
    /// Whether it reaches the file at `path` as object `object`, the one the
    /// index holds there, now: asked of each hit, best first, while the limit
    /// fills, so a stale row (its file moved, or another made in its place)
    /// is never returned.
    fn reaches(&mut self, path: &str, object: u64) -> bool;
    /// `path` as the caller sees it, relative to its `Dir`; `None` for one it
    /// cannot (which [`Access::may_read`] keeps out of every result).
    fn shown<'a>(&self, path: &'a str) -> Option<&'a str>;
}
