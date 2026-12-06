//! A checked geometry, and block ranges split under a size ceiling.

use crate::Error;
use crate::cdb::{self, Cdb, Inquiry};

/// The smallest and largest block size accepted.
pub const MIN_BLOCK: u32 = 512;
pub const MAX_BLOCK: u32 = 65536;

/// What the device said about write protection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protection {
    Writable,
    Protected,
    /// MODE SENSE gave no usable answer. Writes are allowed by [`Disk::plan`];
    /// a caller that wants to be careful treats this as read-only.
    Unknown,
}

/// A device that passed INQUIRY and READ CAPACITY with sane numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Disk {
    inquiry: Inquiry,
    block_size: u32,
    blocks: u64,
    protection: Protection,
}

impl Disk {
    /// A power of two from 512 to 65536 bytes per block, at least one block, and
    /// a capacity that fits 64 bits of bytes.
    pub fn new(
        inquiry: Inquiry,
        block_size: u32,
        blocks: u64,
        protection: Protection,
    ) -> Result<Disk, Error> {
        if !block_size.is_power_of_two() || !(MIN_BLOCK..=MAX_BLOCK).contains(&block_size) {
            return Err(Error::BadBlockSize(block_size));
        }
        if blocks == 0 {
            return Err(Error::EmptyDisk);
        }
        if blocks.checked_mul(u64::from(block_size)).is_none() {
            return Err(Error::CapacityOverflow);
        }
        Ok(Disk {
            inquiry,
            block_size,
            blocks,
            protection,
        })
    }

    pub fn inquiry(&self) -> &Inquiry {
        &self.inquiry
    }

    pub fn block_size(&self) -> u32 {
        self.block_size
    }

    pub fn blocks(&self) -> u64 {
        self.blocks
    }

    /// The capacity in bytes (it fits: checked in `new`).
    pub fn bytes(&self) -> u64 {
        self.blocks * u64::from(self.block_size)
    }

    pub fn protection(&self) -> Protection {
        self.protection
    }

    /// Split `blocks` blocks from `lba` into commands of at most `ceiling` bytes.
    /// A write to a protected disk, a range past the end, and a ceiling under one
    /// block are refused here, before any command is built.
    pub fn plan(&self, lba: u64, blocks: u64, ceiling: u32, write: bool) -> Result<Plan, Error> {
        if write && self.protection == Protection::Protected {
            return Err(Error::WriteProtected);
        }
        match lba.checked_add(blocks) {
            Some(end) if end <= self.blocks => {}
            _ => return Err(Error::OutOfRange),
        }
        let per_chunk = ceiling / self.block_size;
        if per_chunk == 0 {
            return Err(Error::CeilingTooSmall);
        }
        Ok(Plan {
            lba,
            left: blocks,
            per_chunk,
            block_size: self.block_size,
            write,
            offset: 0,
        })
    }
}

/// One command's worth of a transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chunk {
    pub lba: u64,
    pub blocks: u32,
    /// Where this chunk's bytes start in the whole transfer.
    pub offset: u64,
    /// The bytes it moves (at most the ceiling, so it fits a `u32`).
    pub bytes: u32,
    pub write: bool,
}

impl Chunk {
    pub fn cdb(&self) -> Cdb {
        if self.write {
            cdb::write(self.lba, self.blocks)
        } else {
            cdb::read(self.lba, self.blocks)
        }
    }
}

/// The chunks of one transfer, produced one at a time.
#[derive(Clone, Debug)]
pub struct Plan {
    lba: u64,
    left: u64,
    per_chunk: u32,
    block_size: u32,
    write: bool,
    offset: u64,
}

impl Plan {
    /// The chunks still to come (one division, however long the transfer).
    pub fn chunks_left(&self) -> u64 {
        self.left.div_ceil(u64::from(self.per_chunk))
    }
}

impl Iterator for Plan {
    type Item = Chunk;

    fn next(&mut self) -> Option<Chunk> {
        if self.left == 0 {
            return None;
        }
        let blocks = self.left.min(u64::from(self.per_chunk)) as u32;
        let c = Chunk {
            lba: self.lba,
            blocks,
            offset: self.offset,
            bytes: blocks * self.block_size,
            write: self.write,
        };
        self.lba += u64::from(blocks);
        self.left -= u64::from(blocks);
        self.offset += u64::from(c.bytes);
        Some(c)
    }
}
