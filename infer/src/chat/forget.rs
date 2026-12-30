//! Forgetting in the engine (agents M2): a slot keeps a prompt's start and
//! zeroes everything it computed past it, keys, values and the token behind
//! each position, to the end of the slot's buffers. A shorter prompt fed
//! after a longer one only cuts the cache's length, so the tail of the longer
//! one stays in memory; [`Engine::keep_only`] is what clears it.

use super::{Engine, Turn};
use crate::Error;
use alloc::vec::Vec;

/// A slot's token buffer: room for `positions`, every element of it written
/// with zero first. The buffer never grows past that room, since no position
/// is computed past the KV cache's capacity, so all of it stays initialized
/// memory, which [`Engine::keep_only`] zeroes again and [`Engine::zeroed_past`]
/// reads.
pub(super) fn tokens(positions: usize) -> Result<Vec<u32>, Error> {
    let mut cached = Vec::new();
    cached
        .try_reserve_exact(positions)
        .map_err(|_| Error::OutOfMemory)?;
    cached.resize(cached.capacity(), 0);
    cached.clear();
    Ok(cached)
}

impl Engine<'_> {
    /// Keeps the slot in use's first `keep` positions (at most those it holds)
    /// and zeroes every key, value and token after them, the token buffer's
    /// spare room included: nothing the slot computed past them is left in
    /// memory. `keep_only(0)` wipes the slot.
    pub fn keep_only(&mut self, keep: usize) {
        let keep = keep.min(self.cached.len());
        self.kv.zero_from(keep);
        let room = self.cached.capacity();
        self.cached.truncate(keep);
        self.cached.resize(room, 0);
        self.cached.truncate(keep);
    }

    /// How many of the slot's computed tokens start the prompt of `turns`:
    /// what [`Engine::keep_only`] keeps for that prompt as the slot's prefix.
    pub fn shared_with(&self, turns: &[Turn<'_>]) -> usize {
        let prompt = self.chat.conversation(&self.tok, turns);
        self.cached
            .iter()
            .zip(&prompt)
            .take_while(|(a, b)| a == b)
            .count()
    }

    /// Whether every key, value and token of the slot in use from position
    /// `n` on is zero, the token buffer's spare room included: what a check of
    /// a forget reads.
    pub fn zeroed_past(&self, n: usize) -> bool {
        // SAFETY: `tokens` wrote every element of the buffer's capacity when
        // the slot was made, and the buffer never grows past it, so each of
        // these `u32`s is initialized; the slice ends with the borrow of `self`.
        let all =
            unsafe { core::slice::from_raw_parts(self.cached.as_ptr(), self.cached.capacity()) };
        let tokens = all.get(n..).is_none_or(|rest| rest.iter().all(|&t| t == 0));
        tokens && self.kv.zero_past(n)
    }
}
