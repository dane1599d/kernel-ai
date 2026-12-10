//! Music's play queue: tracks by id, the order they play in, repeat, shuffle
//! and the history that Back walks. Pure: nothing here plays a sound, reads a
//! file or keeps time; the player asks "what next?" and says "it ended".
//!
//! **The list and the order.** The queue is a list the person sees (a track
//! can be added, moved and removed in it) and an order the tracks play in:
//! the list's own, or with shuffle a permutation of it. A track is a place in
//! the queue with its own number (a *slot*), so the same track id can be in it
//! twice and the two are different places.
//!
//! **Shuffle** makes the order a permutation from the caller's seed (a fixed
//! splitmix64 and an unbiased Fisher-Yates, so a seed always gives the same
//! order): the current track first, then every other once. No track comes
//! twice before every track has played; at the end of a round, repeat (all or
//! one) shuffles a new one whose first track is not the one that just played.
//! Jumping to a track in shuffle starts a new round with that track first. A
//! track added at the end in shuffle goes to a random place among those still
//! to play this round (after any "play next"); the list shows it at the end.
//! Back in shuffle puts the track it goes back to just before the one that was
//! playing, so after a new round or a jump Next comes back to where it was
//! instead of skipping or repeating tracks.
//!
//! **Play next** puts a track after the current one and after every earlier
//! "play next" still waiting: the first added is the first to play. A move
//! keeps that (what is waiting runs to the last earlier "play next" still after
//! the current track; an ordinary track moved in among them does not count);
//! Back, a jump and turning shuffle on or off start it
//! over, so the next "play next" goes right after the current track.
//!
//! **Repeat** off stops at the end: Next returns none and the last track stays
//! current. All and one go round again at the end, in shuffle with a new round
//! (a person's Next on the last track with repeat-one starts one, as with
//! all); one also plays a track again when it ends by itself.
//!
//! **Removing the current track** while it plays moves on to the one after it
//! in the order, as if it had been skipped (the answer says so, so the player
//! starts it); at the end of the order that is the start again with repeat on
//! (all or one). With repeat off the queue has then *ended*
//! ([`Queue::ended`]): nothing is current and, as after Next at the end, Next
//! returns none, until a track is added after the end (or repeat is turned
//! on, which goes round again).
//!
//! Ceilings: [`MAX_TRACKS`] in the queue (a full queue refuses an add before
//! it allocates) and [`MAX_HISTORY`] in the history (the oldest goes first).
//! Every function is total: an empty queue, an index past the end and a move
//! to the same place are answers, never panics.
//!
//! Cost: play next, remove, move, jump, Back and an add in shuffle are O(n) in
//! the queue's length: a scan for a track's place and an insert's moves in the
//! list and the order (16-byte entries, so at [`MAX_TRACKS`] about 3 MB a
//! call; 10^5 of them on a full queue would be about 10^10 moves). That is
//! fine for a person's taps; a caller putting many tracks in at once adds them
//! at the end, which outside shuffle is O(1), as Next is within a round.

use alloc::vec::Vec;

/// The most tracks in the queue.
pub const MAX_TRACKS: usize = 100_000;
/// How far back Back goes.
pub const MAX_HISTORY: usize = 256;

/// A track: whatever number the caller keeps it by.
pub type TrackId = u32;

/// What happens at the end of a track or of the queue.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    /// Stop after the last track.
    #[default]
    Off,
    /// Go round again.
    All,
    /// Play the same track again when it ends (a person's Next still moves
    /// on, and on the last track goes round again as with `All`).
    One,
}

/// Why the queue refused something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueError {
    /// Already [`MAX_TRACKS`] tracks.
    Full,
    /// No track at that place in the list.
    NoSuchTrack,
}

/// What removing a track did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Removed {
    pub id: TrackId,
    /// It was the current track: `now` is what plays instead.
    pub was_current: bool,
    /// The current track after the removal, if there is one.
    pub now: Option<TrackId>,
}

/// What Back did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Back {
    pub id: TrackId,
    /// There was no history: it is the current track, to play again.
    pub restarted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Item {
    slot: u64,
    id: TrackId,
    /// The `Queue::stamp` this track was put in with by `play_next` (0: it
    /// was not). Only a track stamped with the current one is waiting; it
    /// fits in the padding after `id`, so entries stay 16 bytes.
    stamp: u32,
}

/// The play queue.
#[derive(Clone, Debug, Default)]
pub struct Queue {
    /// The list, as the person sees it.
    items: Vec<Item>,
    /// The play order: a permutation of `items`.
    order: Vec<Item>,
    /// The current track's place in `order`.
    cursor: Option<usize>,
    /// With nothing current, where in `order` Next plays from: 0, or once
    /// the queue has ended, the place after the tracks it played.
    start: usize,
    /// The slots played before, oldest first.
    history: Vec<u64>,
    repeat: Repeat,
    shuffle: bool,
    rng: u64,
    next_slot: u64,
    /// How many places right after the current one in the order (or after
    /// `start`) a new `play_next` goes after: up to the last earlier one
    /// still waiting.
    waiting: usize,
    /// The generation of the waiting run (never 0): a "play next" stamps its
    /// track with it, and wherever the run is dropped it goes up, so only
    /// the tracks put in since then count as waiting after a move.
    stamp: u32,
}

impl Queue {
    pub fn new() -> Queue {
        Queue::default()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub const fn repeat(&self) -> Repeat {
        self.repeat
    }

    pub const fn shuffled(&self) -> bool {
        self.shuffle
    }

    /// The track ids in the list's order.
    pub fn ids(&self) -> impl ExactSizeIterator<Item = TrackId> + '_ {
        self.items.iter().map(|i| i.id)
    }

    /// The track id at `index` of the list.
    pub fn get(&self, index: usize) -> Option<TrackId> {
        self.items.get(index).map(|i| i.id)
    }

    /// The current track: none before anything has played and once the queue
    /// has ended.
    pub fn current(&self) -> Option<TrackId> {
        self.cursor.map(|c| self.order[c].id)
    }

    /// The current track's place in the list.
    pub fn current_index(&self) -> Option<usize> {
        let slot = self.order.get(self.cursor?)?.slot;
        self.items.iter().position(|i| i.slot == slot)
    }

    /// The tracks still to play this round, in order (with repeat they come
    /// round again).
    pub fn upcoming(&self) -> impl Iterator<Item = TrackId> + '_ {
        let from = self.after();
        self.order[from.min(self.order.len())..]
            .iter()
            .map(|i| i.id)
    }

    /// How many tracks Back can go through.
    pub fn history_len(&self) -> usize {
        self.history.len()
    }

    /// The queue has ended: the track playing at the end of the order was
    /// removed with repeat off. Nothing is current and Next returns none, as
    /// at the end, until a track is added after it (or repeat is turned on).
    pub fn ended(&self) -> bool {
        self.cursor.is_none() && self.start > 0
    }

    fn new_item(&mut self, id: TrackId) -> Result<Item, QueueError> {
        if self.items.len() >= MAX_TRACKS {
            return Err(QueueError::Full);
        }
        self.next_slot += 1;
        Ok(Item {
            slot: self.next_slot,
            id,
            stamp: 0,
        })
    }

    fn current_slot(&self) -> Option<u64> {
        self.cursor.map(|c| self.order[c].slot)
    }

    /// The place in the order of the next track to play.
    fn after(&self) -> usize {
        self.cursor.map_or(self.start, |c| c + 1)
    }

    /// No "play next" is waiting any more: the next one goes right after the
    /// current track, and no track put in so far counts as waiting again.
    fn drop_waiting(&mut self) {
        self.waiting = 0;
        // The generation wraps after 2^32 - 1 drops (the `max(1)` skips 0,
        // which means "not stamped"); a stale stamp would then match again
        // and count as waiting, but that takes about 4.3 billion drops.
        self.stamp = self.stamp.wrapping_add(1).max(1);
    }

    /// A track that left the waiting run (played, or moved behind the current
    /// track) is no "play next" any more, so a later move into the run does
    /// not make it one.
    fn unstamp_outside_run(&mut self) {
        let from = self.after();
        let to = from.saturating_add(self.waiting);
        for (p, i) in self.order.iter_mut().enumerate() {
            if (p < from || p >= to) && i.stamp != 0 {
                i.stamp = 0;
            }
        }
    }

    /// The places in the waiting run holding a track "play next" put in
    /// (stamped with this generation).
    fn stamped_in_run(&self) -> impl Iterator<Item = usize> + '_ {
        let a = self.after();
        let end = a.saturating_add(self.waiting).min(self.order.len());
        (a..end).filter(|&p| self.order[p].stamp == self.stamp)
    }

    /// Cuts the waiting run back to its last stamped track, so ordinary
    /// tracks left at its end (a removal took the "play next" after them)
    /// do not count as waiting.
    fn trim_run(&mut self) {
        let a = self.after();
        self.waiting = self.stamped_in_run().max().map_or(0, |l| l + 1 - a);
    }

    /// After a new round at a wrap: the first is not the track just played
    /// (the last in the history), if there is another.
    fn avoid_replay(&mut self) {
        let last = self.history.last().copied();
        if self.shuffle && self.order.len() > 1 && last == Some(self.order[0].slot) {
            self.order.swap(0, 1);
        }
    }

    fn position(&self, slot: u64) -> Option<usize> {
        self.order.iter().position(|i| i.slot == slot)
    }

    /// Repeat goes round again at the end of the order.
    fn wraps(&self) -> bool {
        self.repeat != Repeat::Off
    }

    // ---- changing the queue ----

    /// Adds a track at the end of the list. In the order it goes at the end
    /// too, or in shuffle at a random place among the tracks still to play
    /// this round, after any "play next" (each place as likely). Returns its
    /// place in the list.
    pub fn add_to_end(&mut self, id: TrackId) -> Result<usize, QueueError> {
        let item = self.new_item(id)?;
        self.items.push(item);
        let mut at = self.order.len();
        if self.shuffle {
            let from = (self.after() + self.waiting).min(at);
            at = from + below(&mut self.rng, (at - from) as u64 + 1) as usize;
        }
        self.order.insert(at, item);
        Ok(self.items.len() - 1)
    }

    /// Adds a track to play right after the current one (at the start when
    /// nothing has played, after the end once the queue has ended), and after
    /// every one added this way before it that is still waiting: the first
    /// "play next" is the first to play. In the list it goes after the track
    /// before it in the order. Returns its place in the list. O(n): see the
    /// module's note on cost.
    pub fn play_next(&mut self, id: TrackId) -> Result<usize, QueueError> {
        let mut item = self.new_item(id)?;
        self.stamp = self.stamp.max(1);
        item.stamp = self.stamp;
        let in_order = (self.after() + self.waiting).min(self.order.len());
        let at = match in_order.checked_sub(1) {
            None => 0,
            Some(p) => {
                let slot = self.order[p].slot;
                let i = self.items.iter().position(|i| i.slot == slot);
                i.map_or(self.items.len(), |i| i + 1)
            }
        };
        self.items.insert(at, item);
        self.order.insert(in_order, item);
        self.waiting += 1;
        Ok(at)
    }

    /// Takes the track at `index` of the list out. If it is the current one
    /// the queue moves on (see the module's note).
    pub fn remove(&mut self, index: usize) -> Result<Removed, QueueError> {
        if index >= self.items.len() {
            return Err(QueueError::NoSuchTrack);
        }
        let item = self.items.remove(index);
        let pos = self.position(item.slot).unwrap_or(0);
        self.order.remove(pos);
        self.history.retain(|&s| s != item.slot);
        let after = self.after();
        let mut was_current = false;
        match self.cursor {
            Some(c) if pos == c => {
                was_current = true;
                self.waiting = self.waiting.saturating_sub(1);
                self.cursor = if c < self.order.len() {
                    Some(c)
                } else if c > 0 && self.wraps() {
                    self.new_round(None);
                    self.avoid_replay();
                    Some(0)
                } else {
                    // Repeat off at the end: the queue has ended (or is empty).
                    self.start = c;
                    None
                };
            }
            Some(c) if pos < c => self.cursor = Some(c - 1),
            None if pos < self.start => self.start -= 1,
            _ if pos < after + self.waiting => self.waiting -= 1,
            _ => {}
        }
        self.trim_run();
        Ok(Removed {
            id: item.id,
            was_current,
            now: self.current(),
        })
    }

    /// Moves the track at `from` to `to` in the list (past the end is the
    /// end, the same place no change). In shuffle the order is not touched,
    /// only the list the person sees. Otherwise the order follows: the
    /// current track stays current (an ended queue's end stays after the
    /// track it followed), and what "play next" put in still plays first in,
    /// first out, before a later one. Returns where it went.
    pub fn move_track(&mut self, from: usize, to: usize) -> Result<usize, QueueError> {
        if from >= self.items.len() {
            return Err(QueueError::NoSuchTrack);
        }
        let to = to.min(self.items.len() - 1);
        if from == to {
            return Ok(to);
        }
        let item = self.items.remove(from);
        self.items.insert(to, item);
        if !self.shuffle {
            // The order is the list: the same move, and every place in it
            // goes where its track went.
            let new = |p: usize| {
                if p == from {
                    return to;
                }
                let p = p - usize::from(p > from);
                p + usize::from(p >= to)
            };
            // Only tracks "play next" put in count as waiting, not an
            // ordinary one moved in among them (no allocation: a scan).
            self.unstamp_outside_run();
            let last = self.stamped_in_run().map(new).max();
            let moved = self.order.remove(from);
            self.order.insert(to, moved);
            self.cursor = self.cursor.map(new);
            if self.ended() {
                self.start = new(self.start - 1) + 1;
            }
            let after = self.after();
            self.waiting = last.filter(|&l| l >= after).map_or(0, |l| l + 1 - after);
        }
        Ok(to)
    }

    /// Empties the queue and the history. Repeat and shuffle stay as set.
    pub fn clear(&mut self) {
        self.items.clear();
        self.order.clear();
        self.history.clear();
        self.cursor = None;
        self.start = 0;
        self.drop_waiting();
    }

    pub fn set_repeat(&mut self, repeat: Repeat) {
        self.repeat = repeat;
    }

    /// Turns shuffle on (from `seed`; on again with another seed shuffles
    /// again) or off. On keeps the current track first and shuffles the rest
    /// (with nothing current, all of it, so an ended queue starts afresh);
    /// off puts the order back to the list's, the current track where it is
    /// (an ended queue's end after the track it followed). Either way the
    /// next "play next" goes right after the current track: a toggle drops
    /// the place of those still waiting (on shuffles them in with the rest).
    pub fn set_shuffle(&mut self, on: bool, seed: u64) {
        self.shuffle = on;
        if on {
            self.rng = seed;
            let cur = self.cursor.map(|c| self.order[c]);
            self.new_round(cur);
        } else {
            let cur = self.current_slot();
            let end = self.ended().then(|| self.order[self.start - 1].slot);
            self.order.clone_from(&self.items);
            self.cursor = cur.and_then(|s| self.position(s));
            self.start = end.and_then(|s| self.position(s)).map_or(0, |p| p + 1);
            self.drop_waiting();
        }
    }

    // ---- playing ----

    /// A new order: shuffled if shuffle is on (`first`, if any, leading and
    /// current), else the list's.
    fn new_round(&mut self, first: Option<Item>) {
        self.drop_waiting();
        self.start = 0;
        if !self.shuffle {
            self.order.clone_from(&self.items);
            self.cursor = first.and_then(|f| self.position(f.slot));
            return;
        }
        let mut rest: Vec<Item> = self
            .items
            .iter()
            .copied()
            .filter(|i| first.is_none_or(|f| f.slot != i.slot))
            .collect();
        let mut rng = self.rng;
        for i in (1..rest.len()).rev() {
            rest.swap(i, below(&mut rng, i as u64 + 1) as usize);
        }
        self.rng = rng;
        self.order.clear();
        self.order.extend(first);
        self.order.extend(rest);
        self.cursor = first.map(|_| 0);
    }

    fn remember(&mut self, slot: u64) {
        if self.history.len() >= MAX_HISTORY {
            self.history.remove(0);
        }
        self.history.push(slot);
    }

    /// Next, as a person asks for it: the track after the current one in the
    /// order (the first, when nothing has played; once the queue has ended, a
    /// track added after the end). At the end, repeat all or one starts a new
    /// round and repeat off returns none and changes nothing.
    pub fn next_track(&mut self) -> Option<TrackId> {
        let Some(c) = self.cursor else {
            if self.start < self.order.len() {
                self.cursor = Some(self.start);
                self.start = 0;
                self.waiting = self.waiting.saturating_sub(1);
            } else if self.ended() && self.wraps() {
                self.new_round(None);
                self.avoid_replay();
                self.cursor = Some(0);
            } else {
                return None;
            }
            return self.current();
        };
        let here = self.order[c];
        if c + 1 < self.order.len() {
            self.remember(here.slot);
            self.cursor = Some(c + 1);
            self.waiting = self.waiting.saturating_sub(1);
        } else if self.wraps() {
            self.remember(here.slot);
            self.new_round(None);
            self.avoid_replay();
            self.cursor = Some(0);
        } else {
            return None;
        }
        self.current()
    }

    /// The current track ended by itself: the same again for repeat-one,
    /// else [`next_track`](Self::next_track).
    pub fn track_ended(&mut self) -> Option<TrackId> {
        match (self.repeat, self.current()) {
            (Repeat::One, Some(id)) => Some(id),
            _ => self.next_track(),
        }
    }

    /// Back: the track played before, off the history; with none, the current
    /// track again. None with no history and nothing current (an empty or
    /// ended queue). In shuffle the track goes back in just before the one
    /// that was playing (before the next one, with nothing current), so Next
    /// comes back to it and the round goes on, even after a new round or a
    /// jump.
    pub fn back(&mut self) -> Option<Back> {
        while let Some(slot) = self.history.pop() {
            let Some(pos) = self.position(slot) else {
                continue;
            };
            let mut at = pos;
            if self.shuffle {
                let before = self.cursor.unwrap_or(self.start);
                at = if pos < before { before - 1 } else { before };
                if pos < at {
                    self.order[pos..=at].rotate_left(1);
                } else {
                    self.order[at..=pos].rotate_right(1);
                }
            }
            self.cursor = Some(at);
            self.start = 0;
            self.drop_waiting();
            return Some(Back {
                id: self.order[at].id,
                restarted: false,
            });
        }
        self.current().map(|id| Back {
            id,
            restarted: true,
        })
    }

    /// Plays the track at `index` of the list now. The one already playing
    /// is not put in the history again; in shuffle this starts a new round
    /// with it first.
    pub fn jump_to(&mut self, index: usize) -> Result<TrackId, QueueError> {
        let item = *self.items.get(index).ok_or(QueueError::NoSuchTrack)?;
        if self.current_slot() == Some(item.slot) {
            return Ok(item.id);
        }
        if let Some(s) = self.current_slot() {
            self.remember(s);
        }
        self.new_round(Some(item));
        Ok(item.id)
    }
}

/// splitmix64.
fn next_u64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// A number from 0 to `n` - 1, without the bias of a remainder.
fn below(state: &mut u64, n: u64) -> u64 {
    let zone = u64::MAX - u64::MAX % n;
    loop {
        let r = next_u64(state);
        if r < zone {
            return r % n;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Item;

    #[test]
    fn an_entry_stays_16_bytes() {
        // The play-next stamp lives in the padding after the id.
        assert_eq!(core::mem::size_of::<Item>(), 16);
    }
}
