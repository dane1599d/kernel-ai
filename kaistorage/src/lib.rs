//! kaistorage: web storage's model, for localStorage and sessionStorage.
//!
//! The browser app holds one [`Area`] for localStorage and one for
//! sessionStorage. Each is a set of partitions, and a partition is a sorted map
//! of keys to values. The partition key is a type the caller picks, so this
//! crate never looks inside a URL. For localStorage it is the storage key (site
//! and origin), and for sessionStorage it also names the browsing session.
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
//! and the partition keeps what it held before.
//!
//! What the HTML standard leaves to the user agent:
//!
//! - `key(n)` walks keys in code-unit order. The order stays fixed while no key
//!   is added or removed, as the standard asks.
//! - The defaults in [`Limits`] are 5 Mi code units per partition (10 MiB of
//!   UTF-16), 65,536 entries per partition and 4,096 partitions.

#![no_std]

extern crate alloc;

mod area;
mod blob;

pub use area::{Area, Drained, Event};
pub use blob::BlobError;

/// A document, as the caller numbers them: one per window or worker global
/// that can see storage.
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
    /// The partitions that hold anything. A write that would start one more
    /// is refused, so the partitions can't grow without bound.
    pub max_partitions: usize,
    /// The documents attached at once.
    pub max_documents: usize,
    /// The events queued for one document. Past it the oldest is dropped and
    /// counted in [`Drained::missed`].
    pub max_queued: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            quota: 5 << 20,
            max_entries: 1 << 16,
            max_partitions: 1 << 12,
            max_documents: 1 << 12,
            max_queued: 1 << 10,
        }
    }
}

/// Why a call on an [`Area`] was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The write would cross the quota, the entry cap or the partition cap.
    /// Nothing was changed.
    QuotaExceeded,
    /// The document is not attached.
    NoDocument,
    /// [`Limits::max_documents`] documents are attached already.
    TooManyDocuments,
}
