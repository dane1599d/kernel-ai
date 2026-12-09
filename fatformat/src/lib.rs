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
//!   volume of 66,600 units or less, or one that ends up with fewer than 65,526
//!   clusters, is [`Error::TooSmall`] (fatgen103 makes 65,525 FAT32, but FatFs
//!   counts it as FAT16); one over 2^32 - 1 sectors, or with more than
//!   268,435,445 clusters, is [`Error::TooLarge`];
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
//! What is written, exactly: sectors 0 to `reserved - 1` (all the reserved
//! sectors), both FATs, the root cluster, and the last 768 KiB of the partition
//! ([`TAIL_BYTES`]: the last 1536 or 192 sectors). Nothing else: the rest of the
//! data area is not touched.
//!
//! What a power cut leaves. The order is:
//! 1. the last sector is overwritten with zeros, and flushed, before anything
//!    else is written. NTFS keeps its backup boot sector there, which ntfs.sys
//!    mounts the volume by when sector 0 is not NTFS: it is gone before sector 0
//!    is, so a zero sector 0 is never beside it. No FAT12, FAT16, FAT32, exFAT
//!    or ext volume keeps anything it is found by in the last sector.
//! 2. sector 0 is overwritten with zeros, and flushed, before anything but the
//!    last sector is written. An older FAT12 or FAT16 volume has one reserved
//!    sector and its first FAT right after it, in the sectors step 3 zeroes:
//!    with its boot sector whole, it would mount with its two FATs disagreeing,
//!    and its first write would cross-link files.
//! 3. the rest of the last 768 KiB and the reserved sectors 1 and up are
//!    overwritten with zeros, and flushed. That removes the rest of what an
//!    older file system is found by other than its first sector: the backup
//!    boot sector at 6, exFAT's backup boot region, ext's superblock, md 1.2's
//!    superblock (4 KiB in), md 0.90 and 1.0 superblocks, and the two ZFS
//!    labels at the end (within 768 KiB of the end, whatever the size). The two
//!    ZFS labels at the start (the first 512 KiB, of which this clears the first
//!    16 KiB or so) and the data area are not wiped. It is flushed before step 4
//!    so that a device that reorders writes inside a flush interval cannot land
//!    anything of the new volume beside a backup of an older one that a driver
//!    would fall back to.
//! 4. FSInfo and its backup, sectors 2 and 8, both FATs, the root cluster; then a
//!    flush.
//! 5. the boot sector, then a flush.
//! 6. the backup boot sector, then a flush.
//!
//! A cut before sector 0's zeros land leaves the older volume as it was, its
//! last sector zeroed or not (on an older FAT volume that is free space, or one
//! sector of the file or directory in its last cluster (zeros only; its FATs are
//! untouched), never what the volume is found by). From sector
//! 0's zeros until the boot sector lands, a cut leaves a partition with no boot
//! sector and nothing a FAT driver finds: unmountable rather than half valid.
//! A driver that finds an older volume by something other than sector 0
//! (exFAT's backup boot region, ext's superblock) can find it in steps 2 and 3,
//! with nothing but zeros landed on it, and not after; NTFS's backup in the
//! last sector is zero before sector 0 is. After step 5 the volume is whole
//! with a zeroed backup, and mounts; after step 6 it is complete. A device that
//! reorders writes inside one flush interval cannot land the boot sector early:
//! it is written only after a flush.
//!
//! The reserved sectors are 32 as fatgen103 recommends, so the data area does not
//! usually start on a flash page; [`Options::align_data`] ([`plan_aligned`])
//! rounds them up so that it does.
//!
//! Every write is checked against the partition's size by the one function that
//! writes, so none reaches past the last sector.
//!
//! [`fat16`] formats a partition as FAT16 instead, for SD cards and sticks too
//! small for FAT32: fatgen103's FAT16 table and formula, one reserved sector, a
//! root directory of 512 entries, two FATs, and 4,087 to 65,524 clusters (fewer
//! is [`Error::TooSmall`], since Windows takes 4,085 and 4,086 for FAT12; more
//! [`Error::UseFat32`]). It writes in the same order (the last sector's zeros,
//! sector 0's, the rest of the zeros, the FATs and root, the boot sector, each
//! flushed), without FSInfo or a backup boot sector, which FAT16 does not have.

#![no_std]
#![forbid(unsafe_code)]

pub mod fat16;
mod layout;
mod write;

pub use layout::{Layout, plan, plan_aligned};
pub use write::{Options, TAIL_BYTES, format};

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
    /// 65,526 clusters (FatFs counts 65,525 as FAT16). For [`fat16`]: 8,400
    /// units or fewer, or under 4,087 clusters (which Windows reads as FAT12,
    /// and this crate writes no FAT12).
    TooSmall,
    /// More than 2^32 - 1 sectors, or more clusters than FAT32 can number.
    TooLarge,
    /// Too large for FAT16 ([`fat16`]), where FAT32 is the fit: over 4,194,304
    /// units of 512 bytes (2 GiB, past fatgen103's FAT16 table) or over 65,524
    /// clusters. Format it with [`format`] instead.
    UseFat32,
    /// A cluster size, reserved count or FAT size that is not valid or whose
    /// sums do not fit the boot sector's fields (on FAT16, clusters over 32
    /// KiB).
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
