//! A block cache for the `fs` server (ADR 0004 §7; P2 task 8): CLOCK eviction
//! (mm/src/reclaim.rs's method) over any [`BlockDev`], capped by a block count;
//! 16,384 blocks is the plan's 64 MiB.
//!
//! It is **write-through**: every write goes to the device before the call
//! returns, and a flush is the device's flush. So the device sees exactly the
//! writes and flushes kaifs makes, in the same order, and every crash gate's
//! result holds over a cached device unchanged; `tests/cache.rs` shows the
//! logs are identical. A write or flush the device refuses empties the cache, since
//! a device that gathers writes may report a lost run on a later call.
//! Reads are served from the cache when they can be; written blocks are cached
//! too, since a commit's nodes are read again soon after.

use crate::dev::{BlockDev, DevInfo, IoError};
use crate::{BLOCK, Block};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// The plan's cap: 64 MiB of 4 KiB blocks.
pub const DEFAULT_BLOCKS: usize = (64 << 20) / BLOCK;

/// Blocks in one of the cache's allocations: 4 MiB, which `fs`'s heap maps apart
/// (`kabi::heap::BIG_BYTES`). Allocated one by one, the blocks of a full cache
/// left the heap in pieces, so a sealed file's 2 MiB buffers grew it past the
/// quota.
pub const SLAB: usize = (4 << 20) / BLOCK;

struct Slot {
    addr: u64,
    referenced: bool,
}

/// `dev` behind a CLOCK cache of up to `capacity` blocks.
pub struct Cached<D> {
    pub dev: D,
    capacity: usize,
    slots: Vec<Slot>,
    /// Slot `n`'s block is block `n % SLAB` of slab `n / SLAB`.
    slabs: Vec<Vec<Block>>,
    index: BTreeMap<u64, usize>,
    hand: usize,
    pub hits: u64,
    pub misses: u64,
}

impl<D: BlockDev> Cached<D> {
    /// A cache of `capacity` blocks, at least one.
    pub fn new(dev: D, capacity: usize) -> Self {
        Cached {
            dev,
            capacity: capacity.max(1),
            slots: Vec::new(),
            slabs: Vec::new(),
            index: BTreeMap::new(),
            hand: 0,
            hits: 0,
            misses: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Keeps `data` as block `addr`, evicting by CLOCK when full.
    fn keep(&mut self, addr: u64, data: &Block) {
        if let Some(&at) = self.index.get(&addr) {
            self.slabs[at / SLAB][at % SLAB] = *data;
            self.slots[at].referenced = true;
            return;
        }
        let at = self.slots.len();
        if at < self.capacity {
            if at.is_multiple_of(SLAB) {
                let blocks = SLAB.min(self.capacity - at);
                self.slabs.push(Vec::with_capacity(blocks));
            }
            self.slabs[at / SLAB].push(*data);
            self.index.insert(addr, at);
            self.slots.push(Slot {
                addr,
                referenced: true,
            });
            return;
        }
        // Each block passed over loses its second chance; the first without one
        // goes.
        while self.slots[self.hand].referenced {
            self.slots[self.hand].referenced = false;
            self.hand = (self.hand + 1) % self.slots.len();
        }
        let slot = &mut self.slots[self.hand];
        self.index.remove(&slot.addr);
        self.index.insert(addr, self.hand);
        slot.addr = addr;
        slot.referenced = true;
        self.slabs[self.hand / SLAB][self.hand % SLAB] = *data;
        self.hand = (self.hand + 1) % self.slots.len();
    }

    /// Forgets every block. After any write or flush error the device may have
    /// lost writes it took earlier (one that gathers writes, as `fs`'s does,
    /// reports a lost run on a later call), so no cached block may stand for
    /// what the disk holds: the next reads go to the device.
    fn clear(&mut self) {
        self.slots.clear();
        self.slabs.clear();
        self.index.clear();
        self.hand = 0;
    }
}

impl<D: BlockDev> BlockDev for Cached<D> {
    fn info(&self) -> DevInfo {
        self.dev.info()
    }

    fn read(&mut self, addr: u64, buf: &mut Block) -> Result<(), IoError> {
        if let Some(&at) = self.index.get(&addr) {
            *buf = self.slabs[at / SLAB][at % SLAB];
            self.slots[at].referenced = true;
            self.hits += 1;
            return Ok(());
        }
        self.misses += 1;
        self.dev.read(addr, buf)?;
        self.keep(addr, buf);
        Ok(())
    }

    fn write(&mut self, addr: u64, data: &Block) -> Result<(), IoError> {
        match self.dev.write(addr, data) {
            Ok(()) => {
                self.keep(addr, data);
                Ok(())
            }
            Err(e) => {
                self.clear();
                Err(e)
            }
        }
    }

    fn flush(&mut self) -> Result<(), IoError> {
        let flushed = self.dev.flush();
        if flushed.is_err() {
            self.clear();
        }
        flushed
    }
}
