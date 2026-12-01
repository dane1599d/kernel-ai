//! Agents' answers kept out of the script slot (ADR 0013 section 2; row F4 of
//! `docs/plans/agents-os.md`): the RAM pool and the spill region, on the
//! engine's slot through `infer::kvstore`. `agentsched::jobs` decides where a
//! state goes; this moves it. Each state is keyed by its agent and its job
//! (`kvstore::request_key`), so it comes back for that job's prompt alone, and
//! `restore_slot`'s checks hold: a state that does not check out leaves the slot
//! empty and the answer starts again from its prompt, never from wrong state.
//!
//! **The spill region** is `kai-cache`'s past the two slot regions
//! (`kabi::model::KV_SPILL_REGION`, the founder's choice of 2026-11-06), through
//! MODEL_KV_LOAD and MODEL_KV_SAVE. Its size is found once, by reading: the
//! kernel refuses an offset past its end. Every write is whole blocks of
//! [`SPILL_BLOCK`], which a disk of 512-byte sectors and one of 4 KiB blocks
//! both take whole, and every call moves up to `KV_IO_BYTES`, one request to
//! the disk (S13-1 measured it 28-30% faster than 64 KiB). Opening the store
//! names any file a run of llm before this one left, and idle turns zero them
//! (`infer::kvstore`, `KvStore::tidy`).

use super::{Local, SLOTS};
use agentsched::Place;
use alloc::vec;
use alloc::vec::Vec;
use infer::kvstore::{KvStore, Region, Unkept, request_key};
use infer::segments::Refused;
use kabi::model::{KV_IO_BYTES, KV_SECTOR, KV_SPILL_REGION};
use llmproto::chat;
use user::sys;
use zeroize::Zeroize;

/// What every spill write is whole blocks of: 4 KiB, a whole block of a 4Kn
/// disk and eight sectors of a 512-byte one. The kernel refuses a write of part
/// of a block.
pub const SPILL_BLOCK: u64 = 4096;

/// The `kai-cache` spill region.
pub struct Spill {
    size: u64,
    /// The last block written, to write again with the flush: wiped once it is.
    last: Option<(u64, Vec<u8>)>,
}

impl Spill {
    /// The region, if the disk has one: its size found by halving, from the
    /// largest a `kai-cache` partition could hold past the slot regions.
    pub fn find() -> Option<Self> {
        let mut sector = vec![0u8; KV_SECTOR as usize];
        let mut readable = |at: u64| sys::model_kv_load(KV_SPILL_REGION, at, &mut sector).is_ok();
        if !readable(0) {
            return None;
        }
        // The first sector past the end: between `low` (read) and `high` (not).
        let (mut low, mut high) = (0u64, KV_SECTOR);
        while readable(high) {
            low = high;
            high = high.saturating_mul(2);
            if high > 1 << 44 {
                return None;
            }
        }
        while high - low > KV_SECTOR {
            let mid = (low + (high - low) / 2) / KV_SECTOR * KV_SECTOR;
            match readable(mid) {
                true => low = mid,
                false => high = mid,
            }
        }
        Some(Self {
            size: high / SPILL_BLOCK * SPILL_BLOCK,
            last: None,
        })
    }
}

impl Region for Spill {
    fn block(&self) -> u64 {
        SPILL_BLOCK
    }

    fn step(&self) -> usize {
        KV_IO_BYTES as usize
    }

    fn size(&self) -> u64 {
        self.size
    }

    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> bool {
        sys::model_kv_load(KV_SPILL_REGION, at, buf).is_ok()
    }

    fn write_at(&mut self, at: u64, bytes: &[u8]) -> bool {
        let sent = sys::model_kv_save(KV_SPILL_REGION, at, bytes, false).is_ok();
        let block = SPILL_BLOCK as usize;
        if sent && bytes.len() >= block {
            if let Some((_, mut old)) = self.last.take() {
                old.zeroize();
            }
            let tail = &bytes[bytes.len() - block..];
            self.last = Some((at + (bytes.len() - block) as u64, tail.to_vec()));
        }
        sent
    }

    /// Wipes the copy of the last block, however the spill or zeroing ended.
    fn wipe_kept(&mut self) {
        if let Some((_, mut block)) = self.last.take() {
            block.zeroize();
        }
    }

    /// The kernel flushes with a write: the last block goes again, flushed,
    /// and its copy is wiped.
    fn flush(&mut self) -> bool {
        match self.last.take() {
            Some((at, mut block)) => {
                let flushed = sys::model_kv_save(KV_SPILL_REGION, at, &block, true).is_ok();
                block.zeroize();
                flushed
            }
            None => true,
        }
    }
}

/// The store llm keeps agents' states in.
pub type Store = KvStore<Spill>;

/// A new store of `pool_bytes`, with the spill region if the disk has one.
pub fn store(pool_bytes: u64) -> Store {
    KvStore::new(pool_bytes, Spill::find())
}

impl Local {
    /// The key job `ticket` of agent `badge` is kept under: the script slot's
    /// model and tier, the agent and the job.
    fn kept_key(&mut self, badge: u64, ticket: u64) -> infer::segments::Key {
        let model = self.kv_key(SLOTS.script);
        request_key(&model, badge as u32, ticket)
    }

    /// Bytes the script slot's state would take kept: what the policy weighs.
    pub fn slot_bytes(&mut self) -> u64 {
        self.engine.use_slot(SLOTS.script);
        self.engine.slot_file_bytes() as u64
    }

    /// Keeps the script slot's state, job `ticket`'s answer, at `to`. The
    /// slot still holds it after, so it may yet carry on in place.
    pub fn keep(&mut self, badge: u64, ticket: u64, to: Place) -> Result<(), Unkept> {
        let key = self.kept_key(badge, ticket);
        self.engine.use_slot(SLOTS.script);
        self.kept.park(&self.engine, &key, ticket, kv_place(to))
    }

    /// Moves job `ticket`'s pool snapshot on to `to`: a spill file, or nowhere.
    pub fn demote(&mut self, ticket: u64, to: Place) -> Result<(), Unkept> {
        self.kept.demote(ticket, kv_place(to))
    }

    /// Brings job `ticket`'s kept state back into the script slot for its
    /// `request`: the positions reused, 0 if none was kept.
    pub fn bring_back(
        &mut self,
        badge: u64,
        ticket: u64,
        request: &chat::Request,
    ) -> Result<usize, Refused> {
        let key = self.kept_key(badge, ticket);
        self.engine.use_slot(SLOTS.script);
        let turns = llmproto::local::turns(request);
        self.kept.restore(&mut self.engine, &key, ticket, &turns)
    }

    /// Lets job `ticket`'s kept state go, scrubbed: false if the spill region
    /// failed to take the zeros.
    pub fn let_go(&mut self, ticket: u64) -> bool {
        self.kept.forget(ticket)
    }

    /// Gives the pool `pool_bytes` and looks for the spill region: whether
    /// one was found. States kept before are let go.
    pub fn set_pool(&mut self, pool_bytes: u64) -> bool {
        self.kept = store(pool_bytes);
        self.spills()
    }

    /// Whether a spill region was found.
    pub fn spills(&self) -> bool {
        self.kept.has_region()
    }

    /// The jobs whose states the store holds, in the pool or spilled.
    pub fn kept_states(&self) -> Vec<u64> {
        self.kept.kept()
    }

    /// Spill files named whose zeros have not taken yet.
    pub fn unscrubbed(&self) -> usize {
        self.kept.unscrubbed()
    }

    /// Zeroings that have failed so far.
    pub fn scrub_failures(&self) -> u64 {
        self.kept.scrub_failures()
    }

    /// One step of zeroing named files: at most `budget` bytes.
    pub fn tidy(&mut self, budget: u64) -> infer::kvstore::Tidy {
        self.kept.tidy(budget)
    }

    /// Named files it cannot zero.
    pub fn unzeroable(&self) -> usize {
        self.kept.unzeroable()
    }
}

/// `agentsched`'s place as the store's.
fn kv_place(place: Place) -> infer::kvstore::Place {
    match place {
        Place::Slot => infer::kvstore::Place::Slot,
        Place::Ram => infer::kvstore::Place::Ram,
        Place::Spill => infer::kvstore::Place::Spill,
        Place::Cold => infer::kvstore::Place::Cold,
    }
}
