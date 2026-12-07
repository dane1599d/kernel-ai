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
use user::{println, sys};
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

/// Positions of agents' own KV slot: an `ask`'s prompt and its 512 tokens.
pub const AGENT_POSITIONS: usize = 1024;
/// The least the pool must still hold beside agents' slot for it to be
/// carved: room for one or two snapshots (an ask's is 7-10 MB on the 4B,
/// S13-1). Whatever the pool holds past the slot is that room: fewer kept
/// asks fit in RAM on a smaller pool, and the rest spill to disk. Their own
/// slot is worth more to the person than the room: without it, a script stage
/// after an agent's ask restores the script prompt (about 0.5 s, S13-1).
pub const AGENT_ROOM: u64 = 16 << 20;

/// Agents' own KV slot (ADR 0013 section 2's rung 1, "if memory allows"),
/// carved from llm's pool grant when it holds it and [`AGENT_ROOM`]: agents'
/// `ask`s run there, so they never take the person's script prompt. Without
/// it they share the script slot, as before.
#[derive(Default)]
pub struct AgentSlot {
    /// The slot's index, if carved.
    pub slot: Option<usize>,
    /// The job whose answer it holds: wiped when another's runs or it is let go.
    pub holder: Option<u64>,
    /// The script prompt is restored from its file at the person's next script
    /// stage ([`Local::script_back`]), not on an idle turn.
    pub script_due: bool,
}

/// The store llm keeps agents' states in.
pub type Store = KvStore<Spill>;

/// A new store of `pool_bytes`, with the spill region if the disk has one.
pub fn store(pool_bytes: u64) -> Store {
    KvStore::new(pool_bytes, Spill::find())
}

impl Local {
    /// The slot agents' asks run in: their own, else the script slot.
    pub fn ask_slot(&self) -> usize {
        self.agent.slot.unwrap_or(SLOTS.script)
    }

    /// Carves agents' own slot from a pool of `pool_bytes` if it holds it and
    /// [`AGENT_ROOM`] besides: the bytes it took, 0 if none.
    pub fn carve_agent_slot(&mut self, pool_bytes: u64) -> u64 {
        let about = self.engine.about();
        let positions = AGENT_POSITIONS.min(about.context);
        let Some(need) = about.config.kv_bytes(positions).map(|b| b as u64) else {
            return 0;
        };
        if pool_bytes < need + AGENT_ROOM {
            return 0;
        }
        match self.engine.add_slot(positions) {
            Ok(slot) => {
                self.agent.slot = Some(slot);
                need
            }
            Err(_) => 0,
        }
    }

    /// Agents' slot for job `ticket`'s run, wiped first if it holds another's
    /// answer (kept elsewhere by F4's ladder, or started again from its prompt).
    pub fn use_agent_slot(&mut self, ticket: u64) {
        let slot = self.ask_slot();
        if self.agent.slot.is_some() && self.agent.holder.is_some_and(|h| h != ticket) {
            self.wipe_agent_slot();
        }
        self.agent.holder = self.agent.slot.map(|_| ticket);
        self.engine.use_slot(slot);
    }

    /// Wipes agents' own slot, if there is one: nothing of its answer is kept.
    pub fn wipe_agent_slot(&mut self) {
        if let Some(slot) = self.agent.slot {
            self.engine.use_slot(slot);
            self.engine.wipe_slot();
            self.agent.holder = None;
        }
    }

    /// The script prompt comes back from its file at the person's script stage
    /// (`llm.rs`'s idle turn no longer restores it): `None`, no request read.
    pub fn script_later(&mut self) -> Option<usize> {
        self.agent.script_due = true;
        None
    }

    /// The script slot, its prompt restored first if an agent's job took it; a
    /// file `restore_slot` refuses is prefilled by the script as before.
    pub fn script_back(&mut self) {
        if core::mem::take(&mut self.agent.script_due) {
            self.restore_slot(SLOTS.script);
        }
        self.engine.use_slot(SLOTS.script);
    }

    /// Prompts run in blocks of `tokens` (`infer::PREFILL_TOKENS` for the
    /// person's requests, fewer for agents' jobs: S13-1).
    pub fn prefill_block(&mut self, tokens: usize) {
        self.engine.set_prefill_block(tokens);
    }

    /// What the person's `act` takes to its script stage, if it has one: the
    /// script prompt's key when an agent's job took the slot it shares
    /// ([`Self::script_later`]). `script_due` stays set until the restore runs.
    pub fn script_back_due(&mut self) -> ScriptBack {
        let key = self.agent.script_due.then(|| self.kv_key(SLOTS.script));
        ScriptBack { key, done: false }
    }

    /// The key job `ticket` of agent `badge` is kept under: the script slot's
    /// model and tier, the agent and the job.
    fn kept_key(&mut self, badge: u64, ticket: u64) -> infer::segments::Key {
        let model = self.kv_key(SLOTS.script);
        request_key(&model, badge as u32, ticket)
    }

    /// Bytes the script slot's state would take kept: what the policy weighs.
    pub fn slot_bytes(&mut self) -> u64 {
        self.engine.use_slot(self.ask_slot());
        self.engine.slot_file_bytes() as u64
    }

    /// Keeps the script slot's state, job `ticket`'s answer, at `to`. The
    /// slot still holds it after, so it may yet carry on in place.
    pub fn keep(&mut self, badge: u64, ticket: u64, to: Place) -> Result<(), Unkept> {
        let key = self.kept_key(badge, ticket);
        self.engine.use_slot(self.ask_slot());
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
        self.engine.use_slot(self.ask_slot());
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

/// The script prompt to restore at an `act`'s script stage
/// (`llmproto::local::act::routed`'s `to_script`), as [`Local::script_back`]
/// does for a `script` request: an agent's ask on the script slot it shares
/// left the slot without it, and its file brings it back in about 0.4 s,
/// where computing it again took 40 s on the 4B (S13-1, run 47641213990).
pub struct ScriptBack {
    key: Option<infer::segments::Key>,
    /// Whether the restore ran: `script_due` is then cleared.
    pub done: bool,
}

impl ScriptBack {
    /// Moves `engine` to the script slot `slot`, its prompt restored first if
    /// due, as `restore_slot` logs it; a file it refuses is prefilled by the
    /// script as before.
    pub fn enter(&mut self, engine: &mut infer::chat::Engine<'_>, slot: usize) {
        engine.use_slot(slot);
        if let Some(key) = self.key.take() {
            let started = sys::time_ns();
            let mut input = crate::kvfile::reader(slot as u64);
            let got = llmproto::local::restore(engine, &key, &mut input);
            let ms = (sys::time_ns() - started) / 1_000_000;
            match got {
                Ok(n) => println!("local: KV slot {slot} restored, {n} positions, in {ms} ms"),
                Err(why) => println!("local: KV slot {slot} not restored ({why:?}) in {ms} ms"),
            }
            self.done = true;
        }
    }
}
