//! The `Content-Length` hold. Pieces wait here, in order, in one buffer with
//! a small record each, while the first one's length may join it to those
//! after it.
//!
//! The first held piece settles when its length can be judged: its body
//! ends `length` bytes (as read) after it starts, and a binary search over
//! the held pieces' running ends finds whether a piece ends exactly there.
//! If one does, and the joined text is within the message cap, the pieces
//! to it are one message. If the length falls inside a piece, or the joined
//! text would pass the cap, or the file ends first, the first piece is a
//! message alone, and the next one settles the same way by its own length.
//! While the length reaches past the pieces read so far, they wait.
//!
//! So each piece is pushed once, taken once, and searched for once: the
//! work is linear in the pieces (each search logarithmic), never a re-sum of
//! what is held. The memory held is the pieces' text and a record of
//! [`size_of::<Slot>()`](Slot) bytes each, and is bounded apart from the
//! text: once what it has allocated passes the message cap, the first piece
//! settles alone.

use super::Piece;
use alloc::collections::VecDeque;
use alloc::vec::Vec;

/// One held piece. Offsets are into the hold's buffer, counted from the
/// first byte it ever held.
struct Slot {
    envelope: usize,
    data: usize,
    end: usize,
    /// Where the body starts, from `data`.
    body_start: Option<usize>,
    length: Option<u64>,
    body_raw: u64,
    /// Where the piece's body starts, and where the piece ends, among the
    /// bytes as read.
    raw_body: u64,
    raw_end: u64,
}

/// A message the hold settled: its envelope, bytes, where its body starts,
/// and whether a length joined it.
pub(super) type Settled = (Vec<u8>, Vec<u8>, Option<usize>, bool);

#[derive(Default)]
pub(super) struct Hold {
    buf: Vec<u8>,
    /// Bytes taken off the buffer's front.
    drained: usize,
    slots: VecDeque<Slot>,
    /// The bytes as read so far, through the last piece pushed.
    raw: u64,
    /// Pieces pushed and taken, and comparisons in the searches.
    pub(super) steps: u64,
}

impl Hold {
    pub(super) fn len(&self) -> usize {
        self.slots.len()
    }

    pub(super) fn push(&mut self, piece: Piece) {
        self.steps += 1;
        let envelope = self.drained + self.buf.len();
        self.buf.extend_from_slice(&piece.envelope);
        let data = self.drained + self.buf.len();
        self.buf.extend_from_slice(&piece.data);
        self.raw += piece.sep_raw + piece.data_raw;
        self.slots.push_back(Slot {
            envelope,
            data,
            end: self.drained + self.buf.len(),
            body_start: piece.body_start,
            length: piece.length,
            body_raw: piece.body_raw,
            raw_body: self.raw - piece.body_raw + piece.header_blank,
            raw_end: self.raw,
        });
    }

    fn bytes(&self, from: usize, to: usize) -> &[u8] {
        &self.buf[from - self.drained..to - self.drained]
    }

    /// The text of the first held pieces through `last`, joined as one
    /// message: each later one's envelope line put back as body.
    fn joined(&self, last: usize) -> usize {
        self.slots[last].end - self.slots[0].data + 7 * last
    }

    /// The memory the hold takes, as allocated.
    fn memory(&self) -> usize {
        self.buf.capacity() + self.slots.capacity() * core::mem::size_of::<Slot>()
    }

    /// The next message the held pieces settle, if one is settled: at the
    /// end of the file, every one is.
    pub(super) fn next(&mut self, at_end: bool, max_text: usize) -> Option<Settled> {
        let first = self.slots.front()?;
        let target = first
            .length
            .filter(|&length| first.body_start.is_some() && first.body_raw < length)
            .and_then(|length| first.raw_body.checked_add(length));
        let count = match target {
            None => 1,
            Some(target) => {
                let last = self.slots.len() - 1;
                let short = self.slots[last].raw_end < target;
                if short {
                    // The length reaches past what is read: wait, unless the
                    // file ended or the hold is full.
                    if !at_end && self.joined(last) <= max_text && self.memory() <= max_text {
                        return None;
                    }
                    1
                } else {
                    let mut compared = 0;
                    let found = self.slots.binary_search_by(|s| {
                        compared += 1;
                        s.raw_end.cmp(&target)
                    });
                    self.steps += compared;
                    match found {
                        Ok(at) if self.joined(at) <= max_text => at + 1,
                        // Too long, or the length falls inside a piece.
                        _ => 1,
                    }
                }
            }
        };
        Some(self.take(count))
    }

    /// Takes the first `count` held pieces off as one message.
    fn take(&mut self, count: usize) -> Settled {
        self.steps += count as u64;
        let first = &self.slots[0];
        let envelope = self.bytes(first.envelope, first.data).to_vec();
        let mut bytes = self.bytes(first.data, first.end).to_vec();
        let body_start = first.body_start;
        for slot in self.slots.range(1..count) {
            bytes.extend_from_slice(b"\nFrom ");
            bytes.extend_from_slice(self.bytes(slot.envelope, slot.data));
            bytes.push(b'\n');
            bytes.extend_from_slice(self.bytes(slot.data, slot.end));
        }
        self.slots.drain(..count);
        // The buffer gives back what no held piece needs, once that is half.
        let keep_from = self
            .slots
            .front()
            .map_or(self.drained + self.buf.len(), |s| s.envelope);
        let free = keep_from - self.drained;
        if free * 2 >= self.buf.len() {
            self.buf.drain(..free);
            self.drained = keep_from;
        }
        (envelope, bytes, body_start, count > 1)
    }
}
