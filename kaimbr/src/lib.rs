//! MBR partition tables, read without the standard library (and, in `write`,
//! a one-partition table written). Sans-IO: a
//! [`Reader`] says which sector it wants next (LBA 0, then each EBR of an
//! extended partition) and the caller reads it and passes it in; [`read_table`]
//! does that loop for a caller with a read function. Read-only: nothing here
//! writes, mounts or knows a file system, except that [`probe`] looks at a
//! partition's first sector to confirm the type byte.
//!
//! The disk is the adversary. A table that cannot be read at all is an
//! [`Error`] (no 0x55AA signature, a sector of the wrong size); everything
//! else is read as far as it can be trusted. An entry that cannot be (zero
//! length, past the end of the disk, overlapping another, ...) is left out of
//! [`Table::partitions`] and named in [`Table::problems`], and an EBR chain
//! that loops, runs backwards, leaves the extended partition or passes
//! [`MAX_LOGICALS`] stops there with a problem, keeping the logicals before it.
//! Every address is a `u64` sum made with checked arithmetic.
//!
//! A protective MBR (a 0xEE entry and nothing else) and a hybrid one (0xEE with
//! other entries) come back as [`Outcome::Gpt`]: the answer is to read the GPT
//! (diskmap), not to trust the MBR's other entries.
//!
//! Work is linear in the sectors read: at most 1 + [`MAX_LOGICALS`] sectors,
//! one pass over each, and an ordering of at most 132 entries at the end.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod kind;
mod probe;
mod reader;
mod write;

pub use kind::{Kind, kind_of};
pub use probe::{BpbFault, Found, Probe, probe};
pub use reader::{Reader, Step, read_table};
pub use write::{DEFAULT_ALIGNMENT, MAX_DISK_BYTES, Mbr, Spec, WriteError, write_mbr};

use alloc::vec::Vec;

/// The most EBRs read, so the most logical partitions.
pub const MAX_LOGICALS: usize = 128;

/// One partition, as the table names it. Addresses are in sectors of the
/// disk's logical sector size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Partition {
    /// 1 to 4 for a primary (its slot), 5 and up for a logical (its place in
    /// the chain).
    pub index: u8,
    pub start: u64,
    pub sectors: u64,
    /// The type byte.
    pub ptype: u8,
    pub kind: Kind,
    /// The active (bootable) flag.
    pub active: bool,
    pub logical: bool,
}

impl Partition {
    /// The first sector after the partition. Holds for the partitions the
    /// reader returns (it checked the sum); a `Partition` built by hand with
    /// a start and length that overflow `u64` saturates.
    pub fn end(&self) -> u64 {
        self.start.saturating_add(self.sectors)
    }
}

/// Where a problem was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Where {
    /// A slot (1 to 4) of the MBR.
    Mbr(u8),
    /// An entry of the EBR at this sector.
    Ebr(u64),
}

/// Why an entry or a chain was not used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// A boot flag that is neither 0x00 nor 0x80.
    BadFlag,
    /// A type is set and the length is zero.
    ZeroLength,
    /// The partition ends past the disk, or starts at or past its end.
    PastCapacity,
    /// Start plus length does not fit a `u64`.
    Overflow,
    /// It covers the MBR sector or an EBR sector.
    OverlapsMetadata,
    /// It overlaps a partition that came before it.
    Overlap,
    /// A second extended partition in the MBR.
    SecondExtended,
    /// An extended partition in a logical slot of an EBR.
    NestedExtended,
    /// A logical partition that is not inside the extended one.
    LogicalOutside,
    /// An EBR with no 0x55AA signature.
    EbrSignature,
    /// An EBR link to an EBR already read.
    EbrLoop,
    /// An EBR link to an earlier sector.
    EbrBackwards,
    /// An EBR link outside the extended partition.
    EbrOutside,
    /// More than [`MAX_LOGICALS`] EBRs.
    EbrTooLong,
    /// An EBR link entry whose type is not an extended one.
    BadLink,
    /// An EBR entry that should be empty is not.
    UnusedNotEmpty,
}

/// An entry or chain that was left out, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Problem {
    pub at: Where,
    pub why: Why,
}

/// A table that could be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    /// The disk signature at offset 440.
    pub disk_signature: u32,
    /// The usable partitions: primaries in slot order, then the logicals in
    /// chain order. The extended container is not among them.
    pub partitions: Vec<Partition>,
    /// The extended partition that holds the logicals, if there is one.
    pub extended: Option<Partition>,
    pub problems: Vec<Problem>,
}

/// Why a protective or hybrid MBR sends the caller to the GPT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GptReason {
    /// A 0xEE entry and no other.
    Protective,
    /// A 0xEE entry and others (a hybrid MBR): not to be trusted.
    Hybrid,
}

/// What the disk holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Mbr(Table),
    /// Read the GPT with diskmap instead.
    Gpt(GptReason),
}

/// A table that cannot be read at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The logical sector size is not 512 or 4096.
    SectorSize,
    /// A disk of no sectors.
    NoCapacity,
    /// A sector passed in that is not one logical sector long.
    SectorLen,
    /// No 0x55AA at the end of sector 0.
    NoSignature,
    /// A 0xEE entry that does not start at sector 1. A 0xEE entry means a
    /// GPT-aware tool wrote the disk, so the caller should still try the GPT
    /// (diskmap) before giving up on it.
    OddProtective,
    /// The caller's read of this sector failed.
    ReadFailed(u64),
    /// The reader is done; it wants no more sectors.
    Finished,
}
