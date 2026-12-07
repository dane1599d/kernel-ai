//! The spill region's files (ADR 0013 section 2's third place), so that a
//! forgotten state is gone from the disk too. Every file is named in the
//! region's table ([`super::table`]) before a byte of it is written, and leaves
//! it only once its blocks are zeros on the disk.
//!
//! **Opening.** A store opened over a region reads its table: every file it
//! names, left by an llm that restarted, a reboot or a power cut, counts as
//! taken and is zeroed a step at a time on idle turns ([`KvStore::tidy`]), so
//! the person's first request does not wait for it. An entry that cannot be
//! zeroed (not whole blocks, past the probed end, overflowing) is kept named,
//! never dropped. While the table cannot be read, nothing is spilled and the
//! table is not written: the next idle turn reads it again.
//!
//! **Whole blocks.** Every read and write is whole blocks of [`Region::block`] at
//! a block's offset, in steps of [`Region::step`]: a 4 KiB-block disk refuses a
//! write of part of a block. A file's last block is padded with zeros. The
//! staging buffer holds one step and never grows, so no copy of a file is left
//! in memory given back unwiped.
//!
//! **Zeros that fail.** A spill that fails part way, or a file whose zeroing
//! fails, stays named, its room taken, and is zeroed again on idle turns. Each
//! failure is counted ([`KvStore::scrub_failures`]) for the caller to say.

use super::table::{self, Table, first_file, table_room};
use super::{Extent, KvStore, Region, Tidy, Unkept};
use crate::chat::{Engine, Turn};
use crate::segments::{Key, Refused};
use alloc::vec;
use alloc::vec::Vec;
use zeroize::Zeroize;

/// Whether `region`'s block and step can be used: the step whole blocks.
pub(super) fn usable<R: Region>(region: &R) -> bool {
    let (block, step) = (region.block(), region.step() as u64);
    block > 0 && step > 0 && step.is_multiple_of(block) && region.size() > first_file(block)
}

impl<R: Region> KvStore<R> {
    /// Reads the region's table: what it names is to be zeroed (or kept named,
    /// if it cannot be). A copy that cannot be read leaves the table unread.
    pub(super) fn open_region(&mut self) {
        let Some(region) = self.region.as_mut() else {
            return;
        };
        let room = table_room(region.block()) as usize;
        let (mut a, mut b) = (vec![0u8; room], vec![0u8; room]);
        if !region.read_at(0, &mut a) || !region.read_at(room as u64, &mut b) {
            return;
        }
        let (block, size) = (region.block(), region.size());
        // Both copies ours and neither whole: what they named is unknown.
        let Ok(table) = table::read(&a, &b) else {
            return;
        };
        let Table { seq, files } = table.unwrap_or(Table {
            seq: 0,
            files: Vec::new(),
        });
        self.seq = seq;
        for file in files {
            match table::zeroable(file, block, size) {
                true => self.dirty.push(file),
                false => self.odd.push(file),
            }
        }
        self.table_read = true;
    }

    /// Writes the table's next copy: every file the store holds, every one whose
    /// zeros have not taken, and every one it cannot zero. False if the table
    /// was never read, or the region refused it.
    fn write_table(&mut self) -> bool {
        if !self.table_read {
            return false;
        }
        let Some(region) = self.region.as_mut() else {
            return false;
        };
        let room = table_room(region.block());
        let files: Vec<Extent> = self
            .spills
            .values()
            .chain(&self.dirty)
            .chain(&self.odd)
            .copied()
            .collect();
        let Some(seq) = self.seq.checked_add(1) else {
            return false;
        };
        let Some(copy) = table::encode(seq, &files, room as usize) else {
            return false;
        };
        let written = region.write_at((seq % 2) * room, &copy) && region.flush();
        if written {
            self.seq = seq;
        }
        written
    }

    /// Writes zeros over `len` bytes at `at`, durably.
    fn zero(region: &mut R, at: u64, len: u64) -> bool {
        let step = region.step();
        let zeros = vec![0u8; step];
        let end = at + len;
        let mut next = at;
        let mut ok = true;
        while ok && next < end {
            let len = (end - next).min(step as u64) as usize;
            ok = region.write_at(next, &zeros[..len]);
            next += len as u64;
        }
        let ok = ok && region.flush();
        region.wipe_kept();
        ok
    }

    /// One step of the zeroing: at most `budget` bytes of the files left to
    /// zero, from the first; a file whose zeros all took leaves the table. A
    /// file whose zeros fail goes to the back, so one that never takes does
    /// not hold the others up. Reads the table first, if it could not be read
    /// before.
    pub fn tidy(&mut self, budget: u64) -> Tidy {
        if !self.table_read {
            self.open_region();
            if !self.table_read {
                return Tidy::Unread;
            }
        }
        let Some(first) = self.dirty.first().copied() else {
            return Tidy::Clean;
        };
        let Some(region) = self.region.as_mut() else {
            return Tidy::Clean;
        };
        let block = region.block();
        let len = first.room.min(budget.max(block) / block * block);
        if !Self::zero(region, first.at, len) {
            self.failures += 1;
            self.dirty.rotate_left(1);
            return Tidy::Failed;
        }
        // What is zero need not be named: the rest of the file is.
        self.dirty[0] = Extent {
            at: first.at + len,
            room: first.room - len,
        };
        if self.dirty[0].room == 0 {
            self.dirty.remove(0);
            self.write_table();
        }
        match self.dirty.is_empty() {
            true => Tidy::Clean,
            false => Tidy::More,
        }
    }

    /// Whether the region's table has been read (or there is no region).
    pub fn table_read(&self) -> bool {
        self.table_read || self.region.is_none()
    }

    /// Named files it cannot zero (not whole blocks, past the probed end).
    pub fn unzeroable(&self) -> usize {
        self.odd.len()
    }

    /// Forgets whatever is kept for `request`, so that it is really gone: a
    /// snapshot is wiped before its memory is given back, and a spill file's
    /// blocks are overwritten with zeros and made durable before it leaves the
    /// table (ADR 0013 section 3, forgetting really forgets). False if its zeros
    /// fail: it stays named, its room taken, and is zeroed again on idle turns.
    pub fn forget(&mut self, request: u64) -> bool {
        if let Some(mut snapshot) = self.ram.remove(&request) {
            snapshot.wipe();
        }
        let Some(file) = self.spills.remove(&request) else {
            return true;
        };
        let zeroed = match self.region.as_mut() {
            Some(region) => Self::zero(region, file.at, file.room),
            None => false,
        };
        if !zeroed {
            self.failures += 1;
            self.dirty.push(file);
            return false;
        }
        self.write_table();
        true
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
        // Whole steps of blocks are read into one buffer of a step, and
        // handed out as the engine asks.
        let step = region.step();
        let end = extent.at + extent.room;
        let mut at = extent.at;
        let mut chunk = vec![0u8; step];
        let (mut used, mut filled) = (0, 0);
        let back = engine.restore_slot(key, turns, &mut |out| {
            let mut done = 0;
            while done < out.len() {
                if used == filled {
                    filled = (end - at).min(step as u64) as usize;
                    if filled == 0 || !region.read_at(at, &mut chunk[..filled]) {
                        return false;
                    }
                    (at, used) = (at + filled as u64, 0);
                }
                let take = (out.len() - done).min(filled - used);
                out[done..done + take].copy_from_slice(&chunk[used..used + take]);
                (done, used) = (done + take, used + take);
            }
            true
        });
        chunk.zeroize();
        back
    }

    /// Writes a file of `len` bytes for `request`, from `write`, into the first
    /// room in the region that fits it, and makes it durable. The file is named
    /// in the table before its first byte is written; one that fails is zeroed,
    /// and stays named if its zeros fail too. Nothing spills while the table
    /// is unread.
    pub(crate) fn spill(
        &mut self,
        request: u64,
        len: u64,
        write: impl FnOnce(&mut dyn FnMut(&[u8]) -> bool) -> bool,
    ) -> Result<(), Unkept> {
        let (block, step) = match self.region.as_ref() {
            Some(region) if self.table_read => (region.block(), region.step()),
            _ => return Err(Unkept::NoRoom),
        };
        let room = len.div_ceil(block) * block;
        let at = self.room(room).ok_or(Unkept::NoRoom)?;
        self.spills.insert(request, Extent { at, room });
        if !self.write_table() {
            // Nothing of it was written; the table is as it was.
            self.spills.remove(&request);
            return Err(Unkept::Failed);
        }
        let region = self.region.as_mut().ok_or(Unkept::NoRoom)?;
        let end = at + room;
        let mut next = at;
        // One step's buffer, filled up to its capacity and sent whole: it is
        // never extended past what it holds, so nothing is left in an old one.
        let mut pending: Vec<u8> = Vec::with_capacity(step);
        let capacity = pending.capacity();
        let mut put = |bytes: &[u8], region: &mut R| {
            let fits = next + bytes.len() as u64 <= end;
            let written = fits && region.write_at(next, bytes);
            next += bytes.len() as u64;
            written
        };
        let wrote = write(&mut |mut bytes| {
            while !bytes.is_empty() {
                let take = bytes.len().min(step - pending.len());
                pending.extend_from_slice(&bytes[..take]);
                bytes = &bytes[take..];
                if pending.len() == step {
                    let sent = put(&pending, region);
                    pending.clear();
                    if !sent {
                        return false;
                    }
                }
            }
            true
        });
        // The last block is padded with zeros, which a restore never reads as file.
        pending.resize(pending.len().div_ceil(block as usize) * block as usize, 0);
        let ok = wrote && (pending.is_empty() || put(&pending, region)) && region.flush();
        let ok = ok && next == end;
        region.wipe_kept();
        debug_assert_eq!(pending.capacity(), capacity, "the staging buffer grew");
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
        let mut taken: Vec<Extent> = self
            .spills
            .values()
            .chain(&self.dirty)
            .chain(&self.odd)
            .copied()
            .collect();
        taken.sort_by_key(|e| e.at);
        let block = region.block();
        let mut at = first_file(block);
        // Every gap is inside the region and starts on a block: a named file
        // may be anywhere, the probed end too.
        let fits = |at: u64, end: u64| end.min(size).saturating_sub(at) >= len;
        for e in taken {
            if fits(at, e.at) {
                return Some(at);
            }
            at = at
                .max(e.at.saturating_add(e.room))
                .checked_next_multiple_of(block)?;
        }
        fits(at, size).then_some(at)
    }

    /// Files whose zeros have not taken yet, and named files it cannot zero:
    /// both still in the table, their room taken.
    pub fn unscrubbed(&self) -> usize {
        self.dirty.len() + self.odd.len()
    }

    /// How many zeroings have failed so far, each counted once as it fails.
    pub fn scrub_failures(&self) -> u64 {
        self.failures
    }
}
