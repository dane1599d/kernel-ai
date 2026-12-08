//! `fatformat` (P6 §6.4 H-3): formats a partition as FAT32, for USB sticks and
//! drives. It writes the boot sector and its backup (sector 6), FSInfo and its
//! backup (sector 7), the two FATs and an empty root directory, and nothing
//! else: the MBR or GPT entry that makes the partition is kaimbr's or diskmap's
//! job, and the data area is not touched (free clusters keep whatever they
//! held, as a quick format leaves them).
//!
//! `no_std`, no allocation, no dependencies: the one buffer is a sector on the
//! stack. [`plan`] works out the layout from the partition's size and sector
//! size (512 or 4096) and refuses a size FAT32 cannot have, by name;
//! [`format`] writes it to a [`BlockDev`].
//!
//! The layout follows Microsoft's FAT specification (fatgen103):
//! - the cluster size comes from its table for FAT32 by the volume's size in
//!   512-byte units (up to 260 MB 512 bytes, up to 8 GB 4 KB, up to 16 GB 8 KB,
//!   up to 32 GB 16 KB, above that 32 KB), and never less than a sector; a
//!   volume of 66,600 units or less, or one that ends up with fewer than 65,525
//!   clusters, is [`Error::TooSmall`]; one over 2^32 - 1 sectors, or with more
//!   than 268,435,445 clusters, is [`Error::TooLarge`];
//! - 32 reserved sectors, two FATs of the size its formula gives, the root
//!   directory in cluster 2, FSInfo in sector 1 (its backup in 7) and the boot
//!   sector's backup in sector 6;
//! - FAT entries 0 and 1 are the media byte `0xF8` and the end mark, cluster 2
//!   (the root) is an end mark, and the rest are free; FSInfo says
//!   `clusters - 1` free with the next free hint 3;
//! - the volume serial is the caller's, the label (up to 11 bytes of upper-case
//!   letters, digits, space and ``!#$%&'()-@^_`{}~``, not starting with a
//!   space) is in the boot sector and in the root as a volume-label entry, and
//!   no label is `NO NAME    ` with no entry.
//!
//! What a power cut leaves. The order is:
//! 1. sector 0 and sector 6 (the boot sector and its backup) are overwritten with
//!    zeros, and flushed. From here the volume has no boot sector: nothing
//!    mounts it, and nothing finds a stale backup of an older file system.
//! 2. everything else: the other reserved sectors, FSInfo and its backup, both
//!    FATs, the root cluster; then a flush.
//! 3. the boot sector, then a flush.
//! 4. the backup boot sector, then a flush.
//!
//! A cut in steps 1 to 2 leaves a partition with no boot sector, unmountable
//! rather than half valid. A cut in step 3 before the sector lands is the same;
//! after it, the volume is whole, with a zeroed backup, and mounts. A cut in
//! step 4 leaves a complete volume without its backup. A device that reorders
//! writes inside one flush interval can land step 3 early: the boot sector is
//! written only after a flush, so that cannot happen here.
//!
//! Every write is checked against the partition's size by the one function that
//! writes, so none reaches past the last sector.

#![no_std]
#![forbid(unsafe_code)]

mod layout;
mod write;

pub use layout::{Layout, plan};
pub use write::{Options, format};

/// Largest sector the formatter handles.
pub const MAX_SECTOR: usize = 4096;

/// A partition of equal sectors, written one sector at a time.
pub trait BlockDev {
    /// Bytes in a sector: 512 or 4096.
    fn sector_size(&self) -> usize;
    /// Sectors in the partition.
    fn sectors(&self) -> u64;
    /// Writes sector `lba`; `data` is exactly one sector.
    fn write(&mut self, lba: u64, data: &[u8]) -> Result<(), IoError>;
    /// Makes every write that completed before it durable.
    fn flush(&mut self) -> Result<(), IoError>;
}

/// The device failed a write or flush.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IoError;

/// Why a volume was not laid out or formatted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The sector size is not 512 or 4096.
    BadSectorSize,
    /// Too small for FAT32: 66,600 units of 512 bytes or fewer, or under
    /// 65,525 clusters.
    TooSmall,
    /// More than 2^32 - 1 sectors, or more clusters than FAT32 can number.
    TooLarge,
    /// A cluster size, reserved count or FAT size that is not valid or whose
    /// sums do not fit the boot sector's fields.
    Overflow,
    /// A label with a byte a short name may not have, over 11 bytes, or
    /// starting with a space.
    BadLabel,
    /// The device's sector size or sector count is not the layout's.
    DeviceMismatch,
    /// The device failed.
    Io,
}

impl From<IoError> for Error {
    fn from(_: IoError) -> Self {
        Error::Io
    }
}
