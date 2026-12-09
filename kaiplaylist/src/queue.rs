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
//! twice before every track has played; at the end of a round, repeat-all
//! shuffles a new one whose first track is not the one that just played.
//! Jumping to a track in shuffle starts a new round with that track first.
//!
//! **Removing the current track** while it plays moves on to the one after it
//! in the order, as if it had been skipped (the answer says so, so the player
//! starts it); at the end of the order that is the start again for repeat-all
//! and nothing for the others.
//!
//! Ceilings: [`MAX_TRACKS`] in the queue (a full queue refuses an add before
//! it allocates) and [`MAX_HISTORY`] in the history (the oldest goes first).
//! Every function is total: an empty queue, an index past the end and a move
//! to the same place are answers, never panics.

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
    /// Play the same track again when it ends (a person's Next still moves).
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
    /// The slots played before, oldest first.
    history: Vec<u64>,
    repeat: Repeat,
    shuffle: bool,
    rng: u64,
    next_slot: u64,
    /// How many tracks added by `play_next` are still waiting right after
    /// the current one in the order, so the next one goes after them.
    waiting: usize,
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

    /// The current track.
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
        let from = self.cursor.map_or(0, |c| c + 1);
        self.order[from.min(self.order.len())..]
            .iter()
            .map(|i| i.id)
    }

    /// How many tracks Back can go through.
    pub fn history_len(&self) -> usize {
        self.history.len()
    }

    fn new_item(&mut self, id: TrackId) -> Result<Item, QueueError> {
        if self.items.len() >= MAX_TRACKS {
            return Err(QueueError::Full);
        }
        self.next_slot += 1;
        Ok(Item {
            slot: self.next_slot,
            id,
        })
    }

    fn current_slot(&self) -> Option<u64> {
        self.cursor.map(|c| self.order[c].slot)
    }

    // ---- changing the queue ----

    /// Adds a track at the end of the list and of the order. Returns its
    /// place in the list.
    pub fn add_to_end(&mut self, id: TrackId) -> Result<usize, QueueError> {
        let item = self.new_item(id)?;
        self.items.push(item);
        self.order.push(item);
        Ok(self.items.len() - 1)
    }

    /// Adds a track to play right after the current one (at the start when
    /// nothing is current), and after any added this way before it: the
    /// first "play next" is the first to play. Returns its place in the list.
    pub fn play_next(&mut self, id: TrackId) -> Result<usize, QueueError> {
        let item = self.new_item(id)?;
        let at = self.current_index().map_or(0, |i| i + 1) + self.waiting;
        self.items.insert(at.min(self.items.len()), item);
        let in_order = self.cursor.map_or(0, |c| c + 1) + self.waiting;
        self.order.insert(in_order.min(self.order.len()), item);
        self.waiting += 1;
        Ok(at.min(self.items.len() - 1))
    }

    /// Takes the track at `index` of the list out. If it is the current one
    /// the queue moves on (see the module's note).
    pub fn remove(&mut self, index: usize) -> Result<Removed, QueueError> {
        if index >= self.items.len() {
            return Err(QueueError::NoSuchTrack);
        }
        let item = self.items.remove(index);
        let pos = self
            .order
            .iter()
            .position(|i| i.slot == item.slot)
            .unwrap_or(0);
        self.order.remove(pos);
        self.history.retain(|&s| s != item.slot);
        let mut was_current = false;
        match self.cursor {
            Some(c) if pos < c => self.cursor = Some(c - 1),
            Some(c) if pos > c && pos <= c + self.waiting => self.waiting -= 1,
            None if pos < self.waiting => self.waiting -= 1,
            Some(c) if pos == c => {
                was_current = true;
                self.waiting = self.waiting.saturating_sub(1);
                self.cursor = if self.order.is_empty() {
                    None
                } else if c < self.order.len() {
                    Some(c)
                } else if self.repeat == Repeat::All {
                    self.new_round(None);
                    Some(0)
                } else {
                    None
                };
            }
            _ => {}
        }
        Ok(Removed {
            id: item.id,
            was_current,
            now: self.current(),
        })
    }

    /// Moves the track at `from` to `to` in the list (past the end is the
    /// end, the same place no change). In shuffle the order is not touched,
    /// only the list the person sees. Returns where it went.
    pub fn move_track(&mut self, from: usize, to: usize) -> Result<usize, QueueError> {
        if from >= self.items.len() {
            return Err(QueueError::NoSuchTrack);
        }
        let to = to.min(self.items.len() - 1);
        if from == to {
            return Ok(to);
        }
        let cur = self.current_slot();
        let item = self.items.remove(from);
        self.items.insert(to, item);
        if !self.shuffle {
            self.order.clone_from(&self.items);
            self.cursor = cur.and_then(|s| self.order.iter().position(|i| i.slot == s));
            self.waiting = 0;
        }
        Ok(to)
    }

    /// Empties the queue and the history. Repeat and shuffle stay as set.
    pub fn clear(&mut self) {
        self.items.clear();
        self.order.clear();
        self.history.clear();
        self.cursor = None;
        self.waiting = 0;
    }

    pub fn set_repeat(&mut self, repeat: Repeat) {
        self.repeat = repeat;
    }

    /// Turns shuffle on (from `seed`; on again with another seed shuffles
    /// again) or off. On keeps the current track first and shuffles the rest;
    /// off puts the order back to the list's, the current track where it is.
    pub fn set_shuffle(&mut self, on: bool, seed: u64) {
        self.shuffle = on;
        if on {
            self.rng = seed;
            let cur = self.cursor.map(|c| self.order[c]);
            self.new_round(cur);
        } else {
            let cur = self.current_slot();
            self.order.clone_from(&self.items);
            self.cursor = cur.and_then(|s| self.order.iter().position(|i| i.slot == s));
            self.waiting = 0;
        }
    }

    // ---- playing ----

    /// A new order: shuffled if shuffle is on (`first`, if any, leading and
    /// current), else the list's.
    fn new_round(&mut self, first: Option<Item>) {
        self.waiting = 0;
        if !self.shuffle {
            self.order.clone_from(&self.items);
            self.cursor = first.and_then(|f| self.order.iter().position(|i| i.slot == f.slot));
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
    /// order (the first, when nothing is current). At the end, repeat-all
    /// starts a new round and the others return none and change nothing.
    pub fn next_track(&mut self) -> Option<TrackId> {
        let Some(c) = self.cursor else {
            if self.order.is_empty() {
                return None;
            }
            self.cursor = Some(0);
            self.waiting = self.waiting.saturating_sub(1);
            return self.current();
        };
        let here = self.order[c];
        if c + 1 < self.order.len() {
            self.remember(here.slot);
            self.cursor = Some(c + 1);
            self.waiting = self.waiting.saturating_sub(1);
        } else if self.repeat == Repeat::All {
            self.remember(here.slot);
            self.new_round(None);
            // Not the track that just played, first, if there is another.
            if self.shuffle && self.order.len() > 1 && self.order[0].slot == here.slot {
                self.order.swap(0, 1);
            }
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
    /// track again. None for an empty queue.
    pub fn back(&mut self) -> Option<Back> {
        while let Some(slot) = self.history.pop() {
            if let Some(pos) = self.order.iter().position(|i| i.slot == slot) {
                self.cursor = Some(pos);
                self.waiting = 0;
                return Some(Back {
                    id: self.order[pos].id,
                    restarted: false,
                });
            }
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
