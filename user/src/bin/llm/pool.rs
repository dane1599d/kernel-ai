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
//! kernel refuses an offset past its end.

use super::{Local, SLOTS};
use agentsched::Place;
use alloc::vec;
use alloc::vec::Vec;
use infer::kvstore::{KvStore, Region, Unkept, request_key};
use infer::segments::Refused;
use kabi::model::{KV_SECTOR, KV_SPILL_REGION};
use llmproto::chat;
use user::sys;

/// The `kai-cache` spill region.
pub struct Spill {
    size: u64,
    /// The last sector written, to write again with the flush.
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
            size: high,
            last: None,
        })
    }
}

impl Region for Spill {
    fn block(&self) -> u64 {
        KV_SECTOR
    }

    fn size(&self) -> u64 {
        self.size
    }

    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> bool {
        sys::model_kv_load(KV_SPILL_REGION, at, buf).is_ok()
    }

    fn write_at(&mut self, at: u64, bytes: &[u8]) -> bool {
        let sent = sys::model_kv_save(KV_SPILL_REGION, at, bytes, false).is_ok();
        if sent && bytes.len() >= KV_SECTOR as usize {
            let tail = &bytes[bytes.len() - KV_SECTOR as usize..];
            self.last = Some((at + (bytes.len() as u64 - KV_SECTOR), tail.to_vec()));
        }
        sent
    }

    /// The kernel flushes with a write: the last sector goes again, flushed.
    fn flush(&mut self) -> bool {
        match self.last.take() {
            Some((at, sector)) => sys::model_kv_save(KV_SPILL_REGION, at, &sector, true).is_ok(),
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
