//! Writing a one-partition MBR, so a stick that `fatformat` has formatted has
//! a partition table to be found by. The sector it makes is the whole of what
//! is written: the caller puts it at LBA 0 of the disk and the file system at
//! the partition's first sector.
//!
//! What it is: the partition starts at 1 MiB (or at the alignment asked,
//! which is a whole number of sectors) and runs to the end of the disk (or
//! for the length asked); its type is `0x0C`, FAT32 with LBA addressing
//! (`0x07` and the rest are the caller's to pass); its CHS fields are the
//! LBA-only form `0xFE 0xFF 0xFF`; the boot code is zero; the disk signature
//! is the caller's (0 is allowed, and flagged in the answer, since a zero
//! signature makes Windows think the disk has none); the signature `0x55AA` is
//! at 510. The boot flag is off unless asked.
//!
//! What it refuses (nothing is guessed): a sector size other than 512 or
//! 4096; a disk of no sectors; a disk past 2 TiB, or whose sectors do not fit
//! 32 bits, which is a GPT's job; a start the disk is not big enough for;
//! an alignment that is not a whole number of sectors; a length of 0 or one
//! that ends past the disk; and a type byte that is empty, extended or the
//! protective `0xEE`. Every sum is checked. The result is read back by this
//! crate's own [`read_table`](crate::read_table) in every test.

use crate::Partition;
use crate::kind_of;
use alloc::vec;
use alloc::vec::Vec;

/// The default start of the partition, 1 MiB.
pub const DEFAULT_ALIGNMENT: u64 = 1 << 20;
/// The biggest disk written, 2 TiB.
pub const MAX_DISK_BYTES: u64 = 1 << 41;

/// What to write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spec {
    /// The disk's logical sector size: 512 or 4096.
    pub sector_size: usize,
    /// The disk's size in sectors.
    pub capacity: u64,
    /// The disk signature, at offset 440.
    pub signature: u32,
    /// The partition's type byte: `0x0C` unless the caller says.
    pub ptype: u8,
    /// Where the partition starts, in bytes from the disk's start: a whole
    /// number of sectors, at least one (sector 0 is the MBR).
    pub alignment: u64,
    /// The partition's length in sectors; none is to the end of the disk.
    pub sectors: Option<u64>,
    /// The boot flag.
    pub active: bool,
}

impl Spec {
    /// A FAT32 (LBA) partition from 1 MiB to the end of a `capacity`-sector
    /// disk.
    pub const fn new(sector_size: usize, capacity: u64, signature: u32) -> Spec {
        Spec {
            sector_size,
            capacity,
            signature,
            ptype: 0x0C,
            alignment: DEFAULT_ALIGNMENT,
            sectors: None,
            active: false,
        }
    }
}

/// Why nothing was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteError {
    /// The sector size is not 512 or 4096.
    SectorSize,
    /// A disk of no sectors.
    NoCapacity,
    /// A disk past 2 TiB (or with more than 2^32 sectors): use a GPT.
    TooBig,
    /// The alignment is 0 or not a whole number of sectors.
    BadAlignment,
    /// The disk has no room for a partition after the alignment.
    TooSmall,
    /// A length of 0.
    ZeroLength,
    /// The partition would end past the disk.
    PastEnd,
    /// A type byte that is 0 (empty), extended (`0x05`, `0x0F`, `0x85`) or
    /// protective (`0xEE`).
    BadType,
}

impl core::fmt::Display for WriteError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            WriteError::SectorSize => "the sector size is not 512 or 4096",
            WriteError::NoCapacity => "a disk of no sectors",
            WriteError::TooBig => "a disk past 2 TiB needs a GPT",
            WriteError::BadAlignment => "the alignment is not a whole number of sectors",
            WriteError::TooSmall => "the disk is too small for the partition",
            WriteError::ZeroLength => "a partition of no sectors",
            WriteError::PastEnd => "the partition would end past the disk",
            WriteError::BadType => "not a type for a partition that holds a file system",
        })
    }
}

/// The sector to write at LBA 0, and what it says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mbr {
    /// One logical sector, `sector_size` bytes.
    pub sector: Vec<u8>,
    /// The partition as the table names it (slot 1).
    pub partition: Partition,
    /// The disk signature is 0, which Windows reads as no signature.
    pub signature_is_zero: bool,
}

/// Builds the MBR for `spec`.
pub fn write_mbr(spec: &Spec) -> Result<Mbr, WriteError> {
    let ss = spec.sector_size;
    if ss != 512 && ss != 4096 {
        return Err(WriteError::SectorSize);
    }
    if spec.capacity == 0 {
        return Err(WriteError::NoCapacity);
    }
    // 2 TiB, and a count that fits the table's 32 bits.
    let bytes = spec.capacity.checked_mul(ss as u64);
    if bytes.is_none_or(|b| b > MAX_DISK_BYTES) || spec.capacity > u64::from(u32::MAX) + 1 {
        return Err(WriteError::TooBig);
    }
    if matches!(spec.ptype, 0x00 | 0x05 | 0x0F | 0x85 | 0xEE) {
        return Err(WriteError::BadType);
    }
    if spec.alignment == 0 || !spec.alignment.is_multiple_of(ss as u64) {
        return Err(WriteError::BadAlignment);
    }
    let start = spec.alignment / ss as u64;
    // At least one sector must follow the start.
    if start >= spec.capacity {
        return Err(WriteError::TooSmall);
    }
    let room = spec.capacity - start;
    let sectors = match spec.sectors {
        None => room,
        Some(0) => return Err(WriteError::ZeroLength),
        Some(n) if n > room => return Err(WriteError::PastEnd),
        Some(n) => n,
    };
    // Both fit 32 bits: the start is under the capacity, and the length is
    // within what is left.
    let (start32, sectors32) = (
        u32::try_from(start).map_err(|_| WriteError::TooBig)?,
        u32::try_from(sectors).map_err(|_| WriteError::TooBig)?,
    );
    let mut s = vec![0u8; ss];
    s[440..444].copy_from_slice(&spec.signature.to_le_bytes());
    let e = &mut s[446..462];
    e[0] = if spec.active { 0x80 } else { 0x00 };
    e[1..4].copy_from_slice(&[0xFE, 0xFF, 0xFF]);
    e[4] = spec.ptype;
    e[5..8].copy_from_slice(&[0xFE, 0xFF, 0xFF]);
    e[8..12].copy_from_slice(&start32.to_le_bytes());
    e[12..16].copy_from_slice(&sectors32.to_le_bytes());
    s[510] = 0x55;
    s[511] = 0xAA;
    Ok(Mbr {
        sector: s,
        partition: Partition {
            index: 1,
            start,
            sectors,
            ptype: spec.ptype,
            kind: kind_of(spec.ptype),
            active: spec.active,
            logical: false,
        },
        signature_is_zero: spec.signature == 0,
    })
}
