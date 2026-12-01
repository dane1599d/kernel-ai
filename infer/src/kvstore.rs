//! Where a preempted request's KV state is kept (ADR 0013 section 2, the agents
//! OS plan's F4): the mechanism under `agentsched`'s placement. `agentsched`
//! decides each move (a [`Place`] to another); [`KvStore`] makes it on the
//! engine:
//!
//! - **RAM**: a [`Snapshot`] in the pool, within its byte budget ([`pool_budget`]:
//!   what is free once the model is loaded, up to [`MAX_POOL_BYTES`]);
//! - **spill**: the `kai-kv 1` file ([`crate::segments`]) in a raw [`Region`],
//!   which the OS backs with the `kai-cache` region (the founder, 2026-11-06). A
//!   RAM snapshot the pool demotes is written there as the same file;
//! - **cold**: nothing kept; the next run prefills again.
//!
//! A restore is checked as a file's or a snapshot's always is: anything that does
//! not hold leaves the slot empty, and the run prefills. A state restored or
//! dropped gives its pool bytes or its region room back.

use crate::chat::{Engine, Turn};
use crate::segments::{self, Key, Refused, Snapshot};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// The pool's ceiling (ADR 0013 question 4): 512 MiB.
pub const MAX_POOL_BYTES: u64 = 512 << 20;
#[path = "kvstore_spill.rs"]
mod spill;
#[path = "kvstore_table.rs"]
mod table;
pub use table::{TABLE_MIN, first_file, table_room};

/// The pool for `free_after_load` bytes of memory free once the model is in:
/// all of it up to [`MAX_POOL_BYTES`] (the plan's default for small machines).
pub fn pool_budget(free_after_load: u64) -> u64 {
    free_after_load.min(MAX_POOL_BYTES)
}

/// Where a state is (`agentsched::Place`, as the engine sees it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// In a slot of the engine: nothing to keep.
    Slot,
    Ram,
    Spill,
    Cold,
}

/// Raw bytes a spill file goes to: the `kai-cache` region in the OS, a buffer
/// in the tests. Each call is whole or fails, and moves whole blocks at a
/// block's offset: the store aligns every file to [`Region::block`] and pads
/// its last block. Its start holds two copies of the table of its files
/// ([`table_room`] each; files start at [`first_file`]).
pub trait Region {
    /// The bytes every offset and length is a multiple of: the disk's block.
    fn block(&self) -> u64 {
        1
    }
    /// The most bytes one call moves: whole blocks.
    fn step(&self) -> usize {
        64 << 10
    }
    /// Its bytes.
    fn size(&self) -> u64;
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> bool;
    fn write_at(&mut self, at: u64, bytes: &[u8]) -> bool;
    /// Makes what was written durable.
    fn flush(&mut self) -> bool;
    /// Wipes any copy of written bytes it keeps (a block kept to write again
    /// with the flush): called as every spill and every zeroing ends, however
    /// it ends.
    fn wipe_kept(&mut self) {}
}

/// What one idle turn's zeroing came to ([`KvStore::tidy`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tidy {
    /// No file is left to zero.
    Clean,
    /// A step was zeroed, and files are left: tidy again soon.
    More,
    /// A file's zeros failed: it went to the back, to be tried again later.
    Failed,
    /// The table cannot be read: nothing is zeroed or spilled until it can.
    Unread,
}

/// Why a state was not kept where it was sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unkept {
    /// The pool has no room for it: the policy should have demoted first.
    PoolFull,
    /// No region, or no room in it.
    NoRoom,
    /// The engine or the region failed while copying it.
    Failed,
    /// It is not where the move says it is, or the move goes nowhere.
    Elsewhere,
    /// Coming back, it did not hold for the prompt: the slot is left empty, and
    /// the run prefills.
    Refused(Refused),
}

/// One move of `agentsched`'s (`Decision::Move { request, from, to }`), in the
/// engine's words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Move {
    pub request: u64,
    pub from: Place,
    pub to: Place,
}

/// What a move came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applied {
    /// The state left the slot, or the pool, for where the move sent it.
    Kept,
    /// The state is back in the slot in use: the positions the prompt reuses,
    /// 0 for one kept nowhere.
    Restored(usize),
}

/// The key a request's kept state is checked by, as `agentsched`'s engine rig
/// keys it: `model`'s file and tier, the agent and the request as its pack id,
/// and slot 0, since the state is bound to its request and to no slot.
pub fn request_key(model: &Key, agent: u32, request: u64) -> Key {
    Key {
        pack_id: segments::spill_pack_id(agent, request),
        slot: 0,
        ..*model
    }
}

/// A spill file's place in the region: `room` bytes from `at`, whole blocks,
/// the file first and zeros after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Extent {
    at: u64,
    room: u64,
}

pub struct KvStore<R: Region> {
    budget: u64,
    ram: BTreeMap<u64, Snapshot>,
    spills: BTreeMap<u64, Extent>,
    /// Files let go whose zeros have not taken: still in the table.
    dirty: Vec<Extent>,
    /// Files the table names that cannot be zeroed: kept named.
    odd: Vec<Extent>,
    /// The table's last copy written, and whether it has been read.
    seq: u64,
    table_read: bool,
    /// Zeroings that failed.
    failures: u64,
    region: Option<R>,
}

impl<R: Region> KvStore<R> {
    /// A store with a pool of `budget` bytes, spilling to `region` if any: one
    /// whose step is not whole blocks, or with no room past its table, is
    /// none. It reads the region's table; every file a store before it left
    /// there is zeroed on idle turns ([`KvStore::tidy`]).
    pub fn new(budget: u64, region: Option<R>) -> Self {
        let mut store = Self {
            budget,
            ram: BTreeMap::new(),
            spills: BTreeMap::new(),
            dirty: Vec::new(),
            odd: Vec::new(),
            seq: 0,
            table_read: false,
            failures: 0,
            region: region.filter(spill::usable),
        };
        store.open_region();
        store
    }

    /// The requests it keeps a state for, in the pool or spilled.
    pub fn kept(&self) -> Vec<u64> {
        let mut kept: Vec<u64> = self.ram.keys().chain(self.spills.keys()).copied().collect();
        kept.sort_unstable();
        kept.dedup();
        kept
    }

    /// Whether it has a region to spill to.
    pub fn has_region(&self) -> bool {
        self.region.is_some()
    }

    /// Bytes the pool's snapshots hold.
    pub fn ram_bytes(&self) -> u64 {
        self.ram.values().map(|s| s.bytes() as u64).sum()
    }

    /// Where `request`'s state is: in the pool, spilled, or (as far as the store
    /// knows) in a slot or nowhere.
    pub fn place(&self, request: u64) -> Option<Place> {
        match (
            self.ram.contains_key(&request),
            self.spills.contains_key(&request),
        ) {
            (true, _) => Some(Place::Ram),
            (_, true) => Some(Place::Spill),
            _ => None,
        }
    }

    /// Makes `mv` for agent `agent`'s request, whose prompt is `turns`, on the
    /// engine's slot in use, which the caller has switched to the request's
    /// (out) or to a free one (in). States are keyed by [`request_key`].
    pub fn apply(
        &mut self,
        engine: &mut Engine<'_>,
        model: &Key,
        mv: Move,
        agent: u32,
        turns: &[Turn<'_>],
    ) -> Result<Applied, Unkept> {
        let key = request_key(model, agent, mv.request);
        match (mv.from, mv.to) {
            (Place::Slot, Place::Slot) => Err(Unkept::Elsewhere),
            (Place::Slot, to) => self
                .park(engine, &key, mv.request, to)
                .map(|()| Applied::Kept),
            (Place::Ram, to @ (Place::Spill | Place::Cold)) => {
                self.demote(mv.request, to).map(|()| Applied::Kept)
            }
            (Place::Spill, Place::Cold) => match self.forget(mv.request) {
                true => Ok(Applied::Kept),
                false => Err(Unkept::Failed),
            },
            (_, Place::Slot) => self
                .restore(engine, &key, mv.request, turns)
                .map(Applied::Restored)
                .map_err(Unkept::Refused),
            _ => Err(Unkept::Elsewhere),
        }
    }

    /// Moves `request`'s state out of the engine's slot in use, which holds it
    /// under `key`, to `to`. To [`Place::Cold`] keeps nothing. On an error
    /// nothing is kept, and the slot still holds the state.
    pub fn park(
        &mut self,
        engine: &Engine<'_>,
        key: &Key,
        request: u64,
        to: Place,
    ) -> Result<(), Unkept> {
        // An earlier state of the same request's is replaced.
        self.forget(request);
        match to {
            Place::Slot | Place::Cold => Ok(()),
            Place::Ram => {
                let mut snapshot = Snapshot::new();
                engine
                    .snapshot_slot(key, &mut snapshot)
                    .map_err(|_| Unkept::Failed)?;
                if self.ram_bytes() + snapshot.bytes() as u64 > self.budget {
                    snapshot.wipe();
                    return Err(Unkept::PoolFull);
                }
                self.ram.insert(request, snapshot);
                Ok(())
            }
            Place::Spill => {
                let len = engine.slot_file_bytes() as u64;
                self.spill(request, len, |out| engine.save_slot(key, out).is_ok())
            }
        }
    }

    /// Moves `request`'s RAM snapshot to `to`: [`Place::Spill`], the same file
    /// written from the snapshot, or [`Place::Cold`]. Its pool bytes come back
    /// either way, and the snapshot is wiped; a spill that fails leaves it cold.
    pub fn demote(&mut self, request: u64, to: Place) -> Result<(), Unkept> {
        let mut snapshot = self.ram.remove(&request).ok_or(Unkept::Elsewhere)?;
        let moved = match to {
            Place::Spill => {
                let len = segments::snapshot_file_bytes(&snapshot) as u64;
                self.spill(request, len, |out| {
                    segments::save_snapshot(&snapshot, out).is_ok()
                })
            }
            _ => Ok(()),
        };
        snapshot.wipe();
        moved
    }

    /// Brings `request`'s state back into the engine's slot in use for a prompt
    /// of `turns`: the positions that prompt reuses, 0 for a state kept nowhere
    /// (the run prefills). Kept state is let go either way, scrubbed as
    /// [`KvStore::forget`] does; a refused one leaves the slot empty, as a cold
    /// start.
    pub fn restore(
        &mut self,
        engine: &mut Engine<'_>,
        key: &Key,
        request: u64,
        turns: &[Turn<'_>],
    ) -> Result<usize, Refused> {
        if let Some(mut snapshot) = self.ram.remove(&request) {
            let back = engine.restore_snapshot(key, turns, &snapshot);
            snapshot.wipe();
            return back;
        }
        let Some(extent) = self.spills.get(&request).copied() else {
            return Ok(0);
        };
        let back = self.read_back(engine, key, extent, turns);
        self.forget(request);
        back
    }

    /// The region, for the tests that a forgotten spill is scrubbed.
    #[cfg(test)]
    pub(crate) fn region_mut(&mut self) -> Option<&mut R> {
        self.region.as_mut()
    }

    /// The region back, for the tests that a store opened over it again
    /// zeroes what this one left.
    #[cfg(test)]
    pub(crate) fn into_region(self) -> Option<R> {
        self.region
    }
}
