//! The spill region's files (ADR 0013 section 2's third place), so that a
//! forgotten state is gone from the disk too: every file is in a table at the
//! region's start before a byte of it is written, and leaves it only once its
//! blocks are zeros on the disk. A store opened over a region zeroes every file
//! the table names, left by an llm that restarted, a reboot or a power cut, before
//! it spills anything (the `kai-cache` rule: nothing in it outlives its use).
//!
//! **Whole blocks.** Every read and write is whole blocks of [`Region::block`] at
//! a block's offset, in steps of [`Region::step`]: a 4 KiB-block disk refuses a
//! write of part of a block. A file's last block is padded with zeros.
//!
//! **Zeros that fail.** A spill that fails part way, or a file whose zeroing
//! fails, stays in the table and in the store's own list, its room taken, and is
//! zeroed again at the next let-go and at the next open. Each failure is said
//! to the caller.

use super::{Extent, KvStore, Region, Unkept};
use crate::chat::{Engine, Turn};
use crate::segments::{Key, Refused};
use alloc::vec;
use alloc::vec::Vec;
use zeroize::Zeroize;

/// The table's first bytes.
const MAGIC: [u8; 8] = *b"kaispil1";
/// The table takes at least this much of the region's start.
pub const TABLE_MIN: u64 = 4096;
/// A table entry: a file's offset and its room, little-endian.
const ENTRY: usize = 16;

/// The table's room: whole blocks, at least [`TABLE_MIN`].
pub fn table_room(block: u64) -> u64 {
    TABLE_MIN.div_ceil(block) * block
}

/// Whether `region`'s block and step can be used: the step whole blocks.
pub(super) fn usable<R: Region>(region: &R) -> bool {
    let (block, step) = (region.block(), region.step() as u64);
    block > 0 && step > 0 && step.is_multiple_of(block) && region.size() > table_room(block)
}

impl<R: Region> KvStore<R> {
    /// Zeroes every file the region's table names, then writes an empty table.
    /// A file whose zeroing fails is kept in the table, to be zeroed again.
    pub(super) fn open_region(&mut self) {
        let Some(region) = self.region.as_mut() else {
            return;
        };
        let room = table_room(region.block()) as usize;
        let mut table = vec![0u8; room];
        if region.read_at(0, &mut table) && table[..8] == MAGIC {
            let count = u32::from_le_bytes(table[8..12].try_into().unwrap()) as usize;
            let most = (room - ENTRY) / ENTRY;
            for i in 0..count.min(most) {
                let at = ENTRY * (i + 1);
                let word =
                    |o: usize| u64::from_le_bytes(table[at + o..at + o + 8].try_into().unwrap());
                let extent = Extent {
                    at: word(0),
                    room: word(8),
                };
                if extent.at >= room as u64 && extent.at + extent.room <= region.size() {
                    self.dirty.push(extent);
                }
            }
        }
        self.scrub_dirty();
    }

    /// Writes the table: every file the store holds, and every one whose zeros
    /// have not taken yet. False if the region refused it.
    fn write_table(&mut self) -> bool {
        let Some(region) = self.region.as_mut() else {
            return false;
        };
        let room = table_room(region.block()) as usize;
        let files: Vec<Extent> = self.spills.values().chain(&self.dirty).copied().collect();
        if ENTRY * (files.len() + 1) > room {
            return false;
        }
        let mut table = vec![0u8; room];
        table[..8].copy_from_slice(&MAGIC);
        table[8..12].copy_from_slice(&(files.len() as u32).to_le_bytes());
        for (i, file) in files.iter().enumerate() {
            let at = ENTRY * (i + 1);
            table[at..at + 8].copy_from_slice(&file.at.to_le_bytes());
            table[at + 8..at + 16].copy_from_slice(&file.room.to_le_bytes());
        }
        region.write_at(0, &table) && region.flush()
    }

    /// Writes zeros over `extent`, durably.
    fn zero(region: &mut R, extent: Extent) -> bool {
        let step = region.step();
        let zeros = vec![0u8; step];
        let end = extent.at + extent.room;
        let mut at = extent.at;
        while at < end {
            let len = (end - at).min(step as u64) as usize;
            if !region.write_at(at, &zeros[..len]) {
                return false;
            }
            at += len as u64;
        }
        region.flush()
    }

    /// Zeroes the files whose zeros have not taken, and writes the table
    /// without those that took. False if any is left.
    fn scrub_dirty(&mut self) -> bool {
        let Some(region) = self.region.as_mut() else {
            return self.dirty.is_empty();
        };
        self.dirty.retain(|extent| !Self::zero(region, *extent));
        self.write_table() && self.dirty.is_empty()
    }

    /// Forgets whatever is kept for `request`, so that it is really gone: a
    /// snapshot is wiped before its memory is given back, and a spill file's
    /// blocks are overwritten with zeros and made durable before it leaves the
    /// table (ADR 0013 section 3, forgetting really forgets). False if any file
    /// is left unzeroed: it stays in the table, its room taken, and is zeroed
    /// again at the next let-go and the next open.
    pub fn forget(&mut self, request: u64) -> bool {
        if let Some(mut snapshot) = self.ram.remove(&request) {
            snapshot.wipe();
        }
        match self.spills.remove(&request) {
            Some(extent) => self.dirty.push(extent),
            // Nothing on the disk for it, and nothing left to zero: no IO.
            None if self.dirty.is_empty() => return true,
            None => {}
        }
        self.scrub_dirty()
    }

    /// Fills the engine's slot in use from the spill file at `extent`.
    pub(super) fn read_back(
        &mut self,
        engine: &mut Engine<'_>,
        key: &Key,
        extent: Extent,
        turns: &[Turn<'_>],
    ) -> Result<usize, Refused> {
        let Some(region) = self.region.as_mut() else {
            return Err(Refused::Short);
        };
        // Whole steps of blocks are read, and handed out as the engine asks.
        let step = region.step();
        let end = extent.at + extent.room;
        let mut at = extent.at;
        let mut chunk: Vec<u8> = Vec::new();
        let mut used = 0;
        let back = engine.restore_slot(key, turns, &mut |out| {
            let mut done = 0;
            while done < out.len() {
                if used == chunk.len() {
                    let len = (end - at).min(step as u64) as usize;
                    chunk.resize(len, 0);
                    if len == 0 || !region.read_at(at, &mut chunk) {
                        return false;
                    }
                    (at, used) = (at + len as u64, 0);
                }
                let take = (out.len() - done).min(chunk.len() - used);
                out[done..done + take].copy_from_slice(&chunk[used..used + take]);
                (done, used) = (done + take, used + take);
            }
            true
        });
        chunk.zeroize();
        back
    }

    /// Writes a file of `len` bytes for `request`, from `write`, into the first
    /// room in the region that fits it, and makes it durable. The file is in the
    /// table before its first byte is written; one that fails is zeroed, and
    /// stays in the table if its zeros fail too.
    pub(super) fn spill(
        &mut self,
        request: u64,
        len: u64,
        write: impl FnOnce(&mut dyn FnMut(&[u8]) -> bool) -> bool,
    ) -> Result<(), Unkept> {
        let (block, step) = match self.region.as_ref() {
            Some(region) => (region.block(), region.step()),
            None => return Err(Unkept::NoRoom),
        };
        let room = len.div_ceil(block) * block;
        let at = self.room(room).ok_or(Unkept::NoRoom)?;
        let extent = Extent { at, room };
        self.spills.insert(request, extent);
        if !self.write_table() {
            // Nothing of it was written; the table is as it was, or none.
            self.spills.remove(&request);
            return Err(Unkept::Failed);
        }
        let region = self.region.as_mut().ok_or(Unkept::NoRoom)?;
        let end = at + room;
        let mut next = at;
        let mut pending: Vec<u8> = Vec::with_capacity(step);
        let put = |bytes: &[u8], region: &mut R, next: &mut u64| {
            let fits = *next + bytes.len() as u64 <= end;
            let written = fits && region.write_at(*next, bytes);
            *next += bytes.len() as u64;
            written
        };
        // Whole steps go out as they fill, so every write is whole blocks.
        let wrote = write(&mut |bytes| {
            pending.extend_from_slice(bytes);
            let mut ok = true;
            while ok && pending.len() >= step {
                ok = put(&pending[..step], region, &mut next);
                pending.drain(..step);
            }
            ok
        });
        // The last block is padded with zeros, which a restore never reads as file.
        pending.resize(pending.len().div_ceil(block as usize) * block as usize, 0);
        let ok = wrote
            && (pending.is_empty() || put(&pending, region, &mut next))
            && next == end
            && region.flush();
        pending.zeroize();
        if !ok {
            self.forget(request);
            return Err(Unkept::Failed);
        }
        Ok(())
    }

    /// The lowest offset past the table with `len` free bytes in the region:
    /// extents start at whole blocks, since each takes whole blocks from one.
    fn room(&self, len: u64) -> Option<u64> {
        let region = self.region.as_ref()?;
        let size = region.size();
        let mut taken: Vec<Extent> = self.spills.values().chain(&self.dirty).copied().collect();
        taken.sort_by_key(|e| e.at);
        let mut at = table_room(region.block());
        for e in taken {
            if e.at.saturating_sub(at) >= len {
                return Some(at);
            }
            at = at.max(e.at + e.room);
        }
        (size.saturating_sub(at) >= len).then_some(at)
    }

    /// Files whose zeros have not taken yet: still in the table, room taken.
    pub fn unscrubbed(&self) -> usize {
        self.dirty.len()
    }
}
