//! A KV slot's computed positions saved and restored as one file (ADR 0010 §7,
//! S10-3): a cold pack prefill takes 28-41 s in the guest, a restore well under
//! one. The file is `kai-kv 1`:
//!
//! - a [`HEADER`]-byte header, little-endian: the magic; the [`Key`] (model
//!   SHA-256, engine tier, `pack_id`, slot); the model's layer count and KV width;
//!   the positions; the FNV-1a64 of the token ids and of the KV bytes;
//! - the token ids behind the positions, `u32` each;
//! - each layer's keys, then its values, for those positions, `u16` (f16) each.
//!
//! Restore takes nothing on trust. The key, the shape and both hashes must match,
//! and the file's tokens must share a start with the prompt the caller is about
//! to run, before the slot counts a single position as cached; on any mismatch
//! the slot is left empty and the next reply prefills. As with any cached tokens,
//! the next reply then reuses only the positions its prompt shares with them. Bytes move through a small buffer in both
//! directions, so a 150 MiB slot never needs a second copy in memory.
//!
//! **Preemption (ADR 0013 section 2, S13-1).** A preempted agent's state goes, in
//! this order, to a resident slot of its own (no copy), a [`Snapshot`] in RAM, a spill
//! file, or nowhere. The spill file is this file, with the version and the checksums
//! it already has: the magic is the version (a reader of another is refused as
//! [`Refused::Magic`]), the two hashes cover the token ids and the keys and values (a
//! flipped bit or a stopped writer is refused, and the slot is left empty), and the
//! key names the owner, for which [`spill_pack_id`] makes one agent's request a
//! `pack_id` of its own, so a restore refuses another's file. A [`Snapshot`] is the
//! file without the file: the same key, shape and tokens, checked the same way, and
//! the keys and values copied as they are, with no hash, since RAM does not need one.
//! On the host (release build, Qwen3-4B's shape, 144 KiB a position) a snapshot and
//! restore of 1,024 positions take 11 ms together and a spill round trip, written
//! durable, 1.2 s (`preempt_tests`).

use crate::Error;
use crate::kv::KvCache;
use alloc::vec;
use alloc::vec::Vec;
use quant::Tier;
use zeroize::Zeroizing;

/// `kai-kv 1`.
pub const MAGIC: [u8; 8] = *b"kai-kv 1";
/// The header's bytes; the rest of it is zero.
pub const HEADER: usize = 128;
/// Bytes moved per step.
const CHUNK: usize = 64 << 10;

/// What a file must have been saved for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    /// The model file's SHA-256.
    pub model_sha256: [u8; 32],
    pub tier: Tier,
    /// The skill pack's id (`llmproto::pack::pack_id`), or 0 for a prompt
    /// without one.
    pub pack_id: u64,
    /// The engine's KV slot.
    pub slot: u8,
}

/// Why a file was not restored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Not a `kai-kv 1` file.
    Magic,
    /// Saved for another model, tier, pack or slot.
    Key,
    /// Saved for another layer count or KV width, or for more positions than
    /// the slot holds.
    Shape,
    /// Its tokens do not start the prompt, or do not match their hash.
    Tokens,
    /// Its keys and values do not match their hash.
    Values,
    /// The reader ran out of bytes.
    Short,
}

/// FNV-1a 64, as `kabi::model::Fnv1a`.
struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn update(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}

/// A tier's name in the header's 16 bytes.
fn tier_bytes(tier: Tier) -> [u8; 16] {
    let mut out = [0; 16];
    let name = tier.name().as_bytes();
    out[..name.len().min(16)].copy_from_slice(&name[..name.len().min(16)]);
    out
}

fn tokens_hash(tokens: &[u32]) -> u64 {
    let mut fnv = Fnv::new();
    for token in tokens {
        fnv.update(&token.to_le_bytes());
    }
    fnv.0
}

/// The file's length for `positions` of `kv`.
pub fn file_bytes(kv: &KvCache, positions: usize) -> usize {
    let (layers, width) = kv.shape();
    HEADER + 4 * positions + 2 * 2 * layers * width * positions
}

fn header(
    key: &Key,
    (layers, width): (usize, usize),
    tokens: &[u32],
    values_hash: u64,
) -> [u8; HEADER] {
    let mut h = [0u8; HEADER];
    h[..8].copy_from_slice(&MAGIC);
    h[8..40].copy_from_slice(&key.model_sha256);
    h[40..56].copy_from_slice(&tier_bytes(key.tier));
    h[56..64].copy_from_slice(&key.pack_id.to_le_bytes());
    h[64] = key.slot;
    h[68..72].copy_from_slice(&(layers as u32).to_le_bytes());
    h[72..76].copy_from_slice(&(width as u32).to_le_bytes());
    h[76..80].copy_from_slice(&(tokens.len() as u32).to_le_bytes());
    h[80..88].copy_from_slice(&tokens_hash(tokens).to_le_bytes());
    h[88..96].copy_from_slice(&values_hash.to_le_bytes());
    h
}

/// Each layer's keys then its values for the first `positions`, in file order.
fn rows(kv: &KvCache, positions: usize) -> impl Iterator<Item = &[u16]> {
    let (layers, _) = kv.shape();
    (0..layers).flat_map(move |layer| {
        let (keys, values) = kv.positions(layer, positions);
        [keys, values]
    })
}

/// Little-endian bytes of `halves`, a chunk at a time, to `out`.
fn each_chunk(halves: &[u16], buf: &mut [u8], out: &mut dyn FnMut(&[u8]) -> bool) -> bool {
    halves.chunks(buf.len() / 2).all(|part| {
        for (pair, h) in buf.as_chunks_mut::<2>().0.iter_mut().zip(part) {
            pair.copy_from_slice(&h.to_le_bytes());
        }
        out(&buf[..2 * part.len()])
    })
}

/// Writes the first `tokens.len()` positions of `kv`, which `tokens` produced,
/// as a `kai-kv 1` file to `out`, in order. `out` returning false stops it: the
/// file is then incomplete, and a restore refuses it.
pub(crate) fn save(
    key: &Key,
    kv: &KvCache,
    tokens: &[u32],
    out: &mut dyn FnMut(&[u8]) -> bool,
) -> Result<(), Error> {
    let n = tokens.len().min(kv.len());
    let tokens = &tokens[..n];
    // Staging copies of the slot are wiped as they go (`Zeroizing`).
    let mut buf = Zeroizing::new(vec![0u8; CHUNK]);
    // The values' hash first, so the header can lead.
    let mut fnv = Fnv::new();
    for row in rows(kv, n) {
        each_chunk(row, &mut buf, &mut |bytes| {
            fnv.update(bytes);
            true
        });
    }
    let mut ok = out(&header(key, kv.shape(), tokens, fnv.0));
    let ids = Zeroizing::new(
        tokens
            .iter()
            .flat_map(|t| t.to_le_bytes())
            .collect::<Vec<u8>>(),
    );
    ok = ok && ids.chunks(CHUNK).all(&mut *out);
    ok = ok && rows(kv, n).all(|row| each_chunk(row, &mut buf, out));
    match ok {
        true => Ok(()),
        false => Err(Error::Shape("the KV file's writer stopped")),
    }
}

/// Reads a `kai-kv 1` file from `input` into `kv`, emptied first, for a prompt
/// `prompt`: the tokens restored, which the caller then counts as cached (a
/// reply reuses those its prompt shares). On any refusal `kv` stays empty.
/// `input` fills the buffer it is given, in order, or returns false.
pub(crate) fn restore(
    key: &Key,
    kv: &mut KvCache,
    prompt: &[u32],
    input: &mut dyn FnMut(&mut [u8]) -> bool,
) -> Result<Vec<u32>, Refused> {
    kv.clear();
    let mut h = [0u8; HEADER];
    if !input(&mut h) {
        return Err(Refused::Short);
    }
    if h[..8] != MAGIC {
        return Err(Refused::Magic);
    }
    let u32_at = |at: usize| u32::from_le_bytes(h[at..at + 4].try_into().unwrap()) as usize;
    let u64_at = |at: usize| u64::from_le_bytes(h[at..at + 8].try_into().unwrap());
    if h[8..40] != key.model_sha256
        || h[40..56] != tier_bytes(key.tier)
        || u64_at(56) != key.pack_id
        || h[64] != key.slot
    {
        return Err(Refused::Key);
    }
    let (layers, width) = kv.shape();
    let n = u32_at(76);
    if u32_at(68) != layers || u32_at(72) != width || n > kv.capacity() || n == 0 {
        return Err(Refused::Shape);
    }
    let mut ids = Zeroizing::new(vec![0u8; 4 * n]);
    if !input(&mut ids) {
        return Err(Refused::Short);
    }
    let mut tokens = Zeroizing::new(
        ids.as_chunks::<4>()
            .0
            .iter()
            .map(|b| u32::from_le_bytes(*b))
            .collect::<Vec<u32>>(),
    );
    // A prompt reuses at most all but its last token (the reply needs its
    // logits), as `Engine::reply` does; a file that gives it none is refused
    // before its values are read.
    let shared = tokens
        .iter()
        .zip(prompt)
        .take_while(|(a, b)| a == b)
        .count();
    if tokens_hash(&tokens) != u64_at(80) || shared.min(prompt.len().saturating_sub(1)) == 0 {
        return Err(Refused::Tokens);
    }
    let mut buf = Zeroizing::new(vec![0u8; CHUNK]);
    let mut fnv = Fnv::new();
    for layer in 0..layers {
        let (keys, values) = kv.positions_mut(layer, n);
        for halves in [keys, values] {
            for part in halves.chunks_mut(CHUNK / 2) {
                let bytes = &mut buf[..2 * part.len()];
                if !input(bytes) {
                    return Err(Refused::Short);
                }
                fnv.update(bytes);
                for (h, pair) in part.iter_mut().zip(bytes.as_chunks::<2>().0) {
                    *h = u16::from_le_bytes(*pair);
                }
            }
        }
    }
    if fnv.0 != u64_at(88) {
        return Err(Refused::Values);
    }
    kv.set_len(n);
    Ok(core::mem::take(&mut *tokens))
}

/// [`restore`], its tokens added to `into` (the engine's cached ones) and its
/// own copy of them wiped (F4: an agent's words leave no copy behind).
pub(crate) fn restore_into(
    key: &Key,
    kv: &mut KvCache,
    prompt: &[u32],
    input: &mut dyn FnMut(&mut [u8]) -> bool,
    into: &mut Vec<u32>,
) -> Result<(), Refused> {
    let tokens = Zeroizing::new(restore(key, kv, prompt, input)?);
    into.extend_from_slice(&tokens);
    Ok(())
}

/// [`restore_snapshot`], into `into` as [`restore_into`] does.
pub(crate) fn restore_ram_into(
    key: &Key,
    kv: &mut KvCache,
    prompt: &[u32],
    from: &Snapshot,
    into: &mut Vec<u32>,
) -> Result<(), Refused> {
    let tokens = Zeroizing::new(restore_snapshot(key, kv, prompt, from)?);
    into.extend_from_slice(&tokens);
    Ok(())
}

/// Writes `from` as the `kai-kv 1` file its slot would have been saved as, to
/// `out`, in order: how a RAM snapshot the pool demotes becomes a spill file
/// without the engine (ADR 0013 section 2). The bytes are those [`save`] writes
/// for the same slot. An empty snapshot is refused.
pub fn save_snapshot(from: &Snapshot, out: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), Error> {
    let Some(key) = from.key.as_ref().filter(|_| !from.tokens.is_empty()) else {
        return Err(Error::Shape("an empty snapshot has no file"));
    };
    let mut buf = Zeroizing::new(vec![0u8; CHUNK]);
    let mut fnv = Fnv::new();
    each_chunk(&from.halves, &mut buf, &mut |bytes| {
        fnv.update(bytes);
        true
    });
    let mut ok = out(&header(key, from.shape, &from.tokens, fnv.0));
    let ids = Zeroizing::new(
        from.tokens
            .iter()
            .flat_map(|t| t.to_le_bytes())
            .collect::<Vec<u8>>(),
    );
    ok = ok && ids.chunks(CHUNK).all(&mut *out);
    ok = ok && each_chunk(&from.halves, &mut buf, out);
    match ok {
        true => Ok(()),
        false => Err(Error::Shape("the KV file's writer stopped")),
    }
}

/// The length of the file [`save_snapshot`] writes for `from`.
pub fn snapshot_file_bytes(from: &Snapshot) -> usize {
    HEADER + 4 * from.tokens.len() + 2 * from.halves.len()
}

/// A slot's computed positions held in RAM (ADR 0013 section 2, S13-1): the state
/// of an agent the foreground preempted, when the snapshot pool has room. It is the
/// `kai-kv 1` file without the file: the same key, shape and tokens, checked as a
/// file's are on restore, and the keys and values copied as they are, with no
/// conversion and no hash, since they never leave memory (a spill file carries the
/// hash, for the disk). A snapshot's buffers are kept when it is cleared or saved
/// over, so a pool of them takes its memory once and a switch pays the copy and
/// nothing else. A snapshot of a full slot of Qwen3-4B (2,048 positions, 144 KiB
/// each) is about 288 MiB, and it counts against the pool's `pool_mib` from its
/// first use, since its buffers are kept.
#[derive(Default)]
pub struct Snapshot {
    key: Option<Key>,
    shape: (usize, usize),
    tokens: Vec<u32>,
    /// For each layer, its keys then its values, `positions * width` halves each.
    halves: Vec<u16>,
}

impl Snapshot {
    pub const fn new() -> Self {
        Self {
            key: None,
            shape: (0, 0),
            tokens: Vec::new(),
            halves: Vec::new(),
        }
    }

    /// Positions held, 0 for an empty snapshot.
    pub fn positions(&self) -> usize {
        self.tokens.len()
    }

    /// Bytes of memory the snapshot holds: its tokens and its keys and values, as
    /// the pool counts them.
    pub fn bytes(&self) -> usize {
        4 * self.tokens.len() + 2 * self.halves.len()
    }

    /// The memory reserved for the keys and values and for the tokens, in elements,
    /// for the tests that a snapshot keeps it.
    #[cfg(test)]
    pub(crate) fn capacities(&self) -> (usize, usize) {
        (self.halves.capacity(), self.tokens.capacity())
    }

    /// Overwrites what it holds with zeros, all of its buffers' memory, by
    /// writes the optimiser keeps (`zeroize`), then forgets it: a snapshot let
    /// go leaves no keys, values or tokens in memory given back.
    pub fn wipe(&mut self) {
        use zeroize::Zeroize;
        self.tokens.zeroize();
        self.halves.zeroize();
        self.clear();
    }

    /// Whether every byte of its buffers' memory is zero, for the tests that
    /// a wipe reaches it all.
    #[cfg(test)]
    pub(crate) fn memory_is_zero(&self) -> bool {
        // SAFETY: each buffer was written up to its capacity before (a wipe
        // zeroes it all), so these bytes are initialized; nothing writes them.
        let bytes = |ptr: *const u8, len: usize| unsafe { core::slice::from_raw_parts(ptr, len) };
        bytes(self.halves.as_ptr().cast(), 2 * self.halves.capacity())
            .iter()
            .chain(bytes(
                self.tokens.as_ptr().cast(),
                4 * self.tokens.capacity(),
            ))
            .all(|b| *b == 0)
    }

    /// Forgets what it holds and keeps its buffers.
    pub fn clear(&mut self) {
        self.key = None;
        self.shape = (0, 0);
        self.tokens.clear();
        self.halves.clear();
    }
}

/// A pack id for the state of agent `agent`'s request `request` (their badge and
/// request number): one agent's spill file or snapshot is then refused for any
/// other's, since a restore checks the [`Key`]. FNV-1a 64 of both, never 0, which
/// is the key of a prompt without a pack.
pub fn spill_pack_id(agent: u32, request: u64) -> u64 {
    let mut fnv = Fnv::new();
    fnv.update(b"kai-agent");
    fnv.update(&agent.to_le_bytes());
    fnv.update(&request.to_le_bytes());
    fnv.0.max(1)
}

/// The first `tokens.len()` positions of `kv`, which `tokens` produced, copied into
/// `into`, whatever it held.
pub(crate) fn snapshot(
    key: &Key,
    kv: &KvCache,
    tokens: &[u32],
    into: &mut Snapshot,
) -> Result<(), Error> {
    let n = tokens.len().min(kv.len());
    let (layers, width) = kv.shape();
    into.clear();
    let halves = 2 * layers * width * n;
    into.halves
        .try_reserve_exact(halves)
        .map_err(|_| Error::OutOfMemory)?;
    into.tokens
        .try_reserve_exact(n)
        .map_err(|_| Error::OutOfMemory)?;
    for layer in 0..layers {
        let (keys, values) = kv.positions(layer, n);
        into.halves.extend_from_slice(keys);
        into.halves.extend_from_slice(values);
    }
    into.tokens.extend_from_slice(&tokens[..n]);
    into.key = Some(*key);
    into.shape = (layers, width);
    Ok(())
}

/// Fills `kv`, emptied first, from `from`, for a prompt `prompt`: the tokens
/// restored, which the caller counts as cached. The checks are a file's, except the
/// hash of the keys and values: the key, the shape, the capacity, and a start the
/// tokens share with the prompt. On any refusal `kv` stays empty.
pub(crate) fn restore_snapshot(
    key: &Key,
    kv: &mut KvCache,
    prompt: &[u32],
    from: &Snapshot,
) -> Result<Vec<u32>, Refused> {
    kv.clear();
    if from.key.as_ref() != Some(key) {
        return Err(Refused::Key);
    }
    let (layers, width) = kv.shape();
    let n = from.tokens.len();
    if from.shape != (layers, width) || n > kv.capacity() || n == 0 {
        return Err(Refused::Shape);
    }
    let shared = from
        .tokens
        .iter()
        .zip(prompt)
        .take_while(|(a, b)| a == b)
        .count();
    if shared.min(prompt.len().saturating_sub(1)) == 0 {
        return Err(Refused::Tokens);
    }
    let per_half = n * width;
    for layer in 0..layers {
        let (keys, values) = kv.positions_mut(layer, n);
        let at = 2 * layer * per_half;
        keys.copy_from_slice(&from.halves[at..at + per_half]);
        values.copy_from_slice(&from.halves[at + per_half..at + 2 * per_half]);
    }
    kv.set_len(n);
    Ok(from.tokens.clone())
}
