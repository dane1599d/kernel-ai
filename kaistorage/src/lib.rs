//! kaistorage: web storage's model, for localStorage and sessionStorage.
//!
//! The browser app holds one [`Area`] for localStorage and one for
//! sessionStorage. Each is a set of partitions, and a partition is a sorted map
//! of keys to values. The partition key is a type the caller picks, so this
//! crate never looks inside a URL. For localStorage it is the storage key (the
//! top-level site and the origin), and for sessionStorage it also names the
//! browsing session. The key gives its site through [`StorageKey`], and each
//! site has its own budget of partitions and code units, so one site can't
//! use up what other sites can store, or measure it through those budgets.
//!
//! Three bounds are shared by every site, as memory bounds:
//! [`Limits::max_partitions`], [`Limits::area_quota`] and
//! [`Limits::max_queued_units`]. A site that reaches one of them learns, from
//! its refused write or its missed events, that the others hold much, so
//! the defaults sit far above any one site's budget. [`Area::used_total`] and
//! [`Area::queued_units`] are for the browser, never for pages.
//!
//! A third-party frame's storage counts against the top-level site that
//! embeds it (its key's site), as the partitioning keys it there. So frames on
//! a page share that page's site budget, and an embedded frame can use up
//! what the page itself can store, as it can in browsers that partition the
//! same way.
//!
//! An opaque origin (a sandboxed frame, a `data:` document) has no storage:
//! the HTML standard throws a `SecurityError` there, and the caller must never
//! make a key for one.
//!
//! Keys and values are DOM strings, so they are sequences of UTF-16 code units
//! (`&[u16]`). A lone surrogate is kept as it is, and never replaced or
//! refused. The quota counts the code units of every key and every value in a
//! partition. A write that would cross it, or add an entry past the count cap,
//! or start a partition past the partition cap, is refused with
//! [`Error::QuotaExceeded`], and the old value stays.
//!
//! Documents are attached to the partition they use ([`Area::attach`]), and
//! every read and write names the document it comes from. A change queues a
//! storage [`Event`] for every *other* document attached to that partition. The
//! writer never gets one, and documents of other partitions never do either.
//! [`Area::drain`] hands a document what is queued for it.
//!
//! [`Area::export`] writes a partition as a versioned, checksummed byte form for
//! the caller to keep on disk, and [`Area::restore`] reads it back. Every
//! limit is checked as it reads, so a damaged or hostile blob is refused whole,
//! and the partition keeps what it held before. The checksum catches damage,
//! not tampering: keep blobs where only the browser writes.
//!
//! What the HTML standard leaves to the user agent:
//!
//! - `key(n)` walks keys in code-unit order. The order stays fixed while no key
//!   is added or removed, as the standard asks.
//! - The defaults in [`Limits`] are 5 Mi code units per partition (10 MiB of
//!   UTF-16), 65,536 entries per partition, 256 partitions and 20 Mi code
//!   units per site, and 4,096 partitions and 256 Mi code units (512 MiB) for
//!   the whole area.

#![no_std]

extern crate alloc;

mod area;
mod blob;

pub use area::{Area, Drained, Event};
pub use blob::BlobError;

mod budget;
mod queue;

/// A partition key, and the site it belongs to: each site's partitions and
/// code units are counted against its own budget.
///
/// `site()` must depend only on what `Ord` compares, so two keys that compare
/// equal always give equal sites, and the caller gives sites in one canonical
/// form (lowercased, IDNA-mapped, without a trailing dot). Two spellings of
/// one site would get a budget each.
pub trait StorageKey: Ord + Clone {
    type Site: Ord + Clone;
    /// The site whose budget this partition uses. For a key of top-level
    /// site and origin, the top-level site: a third-party frame's storage
    /// counts against the page that embeds it.
    fn site(&self) -> &Self::Site;
}

/// A `(site, origin)` key: the first field is the site.
impl<S: Ord + Clone, O: Ord + Clone> StorageKey for (S, O) {
    type Site = S;
    fn site(&self) -> &S {
        &self.0
    }
}

/// A document, as the caller numbers them: one per window that can see
/// storage. Storage is on Window only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Doc(pub u64);

/// The ceilings of one [`Area`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The UTF-16 code units of all keys and values in one partition.
    pub quota: usize,
    /// The entries in one partition, so a quota spent on one-unit keys cannot
    /// hold millions of map nodes.
    pub max_entries: usize,
    /// The partitions of one site that hold anything. A write that would
    /// start one more is refused.
    pub max_site_partitions: usize,
    /// The code units of all of one site's partitions, so a site can't spread
    /// itself over many origins (a1.example, a2.example ...) to pass the quota.
    pub site_quota: usize,
    /// The partitions that hold anything, over every site. A memory bound
    /// only: it is shared, so it sits well above what any site reaches.
    pub max_partitions: usize,
    /// The code units of the whole area. A memory bound, shared as
    /// `max_partitions` is.
    pub area_quota: usize,
    /// The documents attached at once.
    pub max_documents: usize,
    /// The events queued for one document. Past it, or past twice the quota
    /// and 8 Ki in units the queued events keep alive (code units of keys and
    /// values, and bytes of URLs), the oldest is dropped and counted in
    /// [`Drained::missed`].
    pub max_queued: usize,
    /// The units every document's queued events keep alive together. Past
    /// it the oldest event of any document is dropped, so documents that
    /// never drain can't hold values the partitions dropped long ago. An
    /// event larger than this, or than a document's own cap, is counted
    /// missed and never queued: only a URL past 8 KiB can make one so.
    pub max_queued_units: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            quota: 5 << 20,
            max_entries: 1 << 16,
            max_site_partitions: 1 << 8,
            site_quota: 20 << 20,
            max_partitions: 1 << 12,
            area_quota: 256 << 20,
            max_documents: 1 << 12,
            max_queued: 1 << 10,
            max_queued_units: 64 << 20,
        }
    }
}

/// Why a call on an [`Area`] was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The write would cross the quota, the entry cap, or the site's or the
    /// area's budget. Nothing was changed.
    QuotaExceeded,
    /// The document is not attached.
    NoDocument,
    /// [`Limits::max_documents`] documents are attached already.
    TooManyDocuments,
}
