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
//! While the length reaches past the pieces read so far, they wait. At the
//! end of the file, a length may also end with the last line, a blank one
//! the `From ` rule took as a separator's: a body that ends in a blank line.
//!
//! So each piece is pushed once, taken once, and searched for once: the
//! work is linear in the pieces (each search logarithmic), never a re-sum of
//! what is held.
//!
//! What is held is judged only by its text: a waiting length is let go only
//! once the joined text passes the message cap. The memory that takes is
//! bounded by the text: the buffer holds at most the joined text and as
//! much again freed or spare (it gives back its front once half is free, and
//! all of it, past 64 KiB, once nothing is held), so about twice the cap; and each piece
//! holds a [`Slot`] of [`size_of::<Slot>()`](Slot) bytes, and is at least
//! 23 bytes of text (an envelope line and a line end), so the records take
//! at most about 2.5 times the cap.

use super::Piece;
use alloc::collections::VecDeque;
use alloc::vec::Vec;

/// `None` in a record's `u32` and `u64` fields.
const NONE32: u32 = u32::MAX;
const NONE64: u64 = u64::MAX;

/// One held piece. `envelope` is an offset into the hold's buffer, counted
/// from the first byte it ever held; the data follows the envelope.
struct Slot {
    envelope: u64,
    envelope_len: u32,
    data_len: u32,
    /// Where the body starts in the data, or [`NONE32`].
    body_start: u32,
    /// Its header's `Content-Length`, or [`NONE64`].
    length: u64,
    /// The body's bytes as read (saturating), and a last blank line the
    /// end of the file took, as read.
    body_raw: u32,
    tail: u32,
    /// Where the piece's body starts, and where the piece ends, among the
    /// bytes as read.
    raw_body: u64,
    raw_end: u64,
}

impl Slot {
    fn data(&self) -> u64 {
        self.envelope + u64::from(self.envelope_len)
    }

    fn end(&self) -> u64 {
        self.data() + u64::from(self.data_len)
    }

    fn body_start(&self) -> Option<usize> {
        (self.body_start != NONE32).then_some(self.body_start as usize)
    }
}

/// A message the hold settled: its envelope, bytes, where its body starts,
/// and whether a length joined it.
pub(super) type Settled = (Vec<u8>, Vec<u8>, Option<usize>, bool);

#[derive(Default)]
pub(super) struct Hold {
    buf: Vec<u8>,
    /// Bytes taken off the buffer's front.
    drained: u64,
    slots: VecDeque<Slot>,
    /// The bytes as read so far, through the last piece pushed.
    raw: u64,
    /// Pieces pushed and taken, and comparisons in the searches.
    pub(super) steps: u64,
}

fn narrow(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(NONE32 - 1)
}

impl Hold {
    pub(super) fn len(&self) -> usize {
        self.slots.len()
    }

    fn at(&self) -> u64 {
        self.drained + self.buf.len() as u64
    }

    pub(super) fn push(&mut self, piece: Piece) {
        self.steps += 1;
        let envelope = self.at();
        self.buf.extend_from_slice(&piece.envelope);
        self.buf.extend_from_slice(&piece.data);
        self.raw += piece.sep_raw + piece.data_raw;
        self.slots.push_back(Slot {
            envelope,
            envelope_len: narrow(piece.envelope.len()),
            data_len: narrow(piece.data.len()),
            body_start: piece.body_start.map_or(NONE32, narrow),
            length: piece.length.unwrap_or(NONE64),
            body_raw: u32::try_from(piece.body_raw).unwrap_or(NONE32 - 1),
            tail: u32::try_from(piece.tail_blank).unwrap_or(0),
            raw_body: self.raw - piece.body_raw + piece.header_blank,
            raw_end: self.raw,
        });
    }

    fn bytes(&self, from: u64, to: u64) -> &[u8] {
        &self.buf[(from - self.drained) as usize..(to - self.drained) as usize]
    }

    /// The text of the first held pieces through `last`, joined as one
    /// message: each later one's envelope line put back as body.
    fn joined(&self, last: usize) -> usize {
        (self.slots[last].end() - self.slots[0].data()) as usize + 7 * last
    }

    /// The next message the held pieces settle, if one is settled: at the
    /// end of the file, every one is.
    pub(super) fn next(&mut self, at_end: bool, max_text: usize) -> Option<Settled> {
        let first = self.slots.front()?;
        let target = (first.length != NONE64)
            .then_some(first.length)
            .filter(|&length| first.body_start != NONE32 && u64::from(first.body_raw) < length)
            .and_then(|length| first.raw_body.checked_add(length));
        let Some(target) = target else {
            return Some(self.take(1, false));
        };
        let last = self.slots.len() - 1;
        let end = &self.slots[last];
        if end.raw_end < target {
            // The length ends with the file's last line, a blank one.
            if at_end && end.raw_end + u64::from(end.tail) == target {
                let joined = self.joined(last) + 1;
                return Some(match joined <= max_text {
                    true => self.take(last + 1, true),
                    false => self.take(1, false),
                });
            }
            // It reaches past what is read: wait, unless the file ended or
            // the joined text is past the cap.
            if !at_end && self.joined(last) <= max_text {
                return None;
            }
            return Some(self.take(1, false));
        }
        let mut compared = 0;
        let found = self.slots.binary_search_by(|s| {
            compared += 1;
            s.raw_end.cmp(&target)
        });
        self.steps += compared;
        Some(match found {
            Ok(at) if self.joined(at) <= max_text => self.take(at + 1, false),
            // Too long, or the length falls inside a piece.
            _ => self.take(1, false),
        })
    }

    /// Takes the first `count` held pieces off as one message, with the
    /// file's last blank line put back when `tail`.
    fn take(&mut self, count: usize, tail: bool) -> Settled {
        self.steps += count as u64;
        let first = &self.slots[0];
        let envelope = self.bytes(first.envelope, first.data()).to_vec();
        let mut bytes = self.bytes(first.data(), first.end()).to_vec();
        let body_start = first.body_start();
        for slot in self.slots.range(1..count) {
            bytes.extend_from_slice(b"\nFrom ");
            bytes.extend_from_slice(self.bytes(slot.envelope, slot.data()));
            bytes.push(b'\n');
            bytes.extend_from_slice(self.bytes(slot.data(), slot.end()));
        }
        if tail {
            bytes.push(b'\n');
        }
        self.slots.drain(..count);
        match self.slots.front() {
            // Nothing held: a large buffer goes back whole, a small one is
            // kept for the next.
            None => {
                self.drained = self.at();
                self.buf.clear();
                if self.buf.capacity() > 1 << 16 {
                    self.buf = Vec::new();
                }
                if self.slots.capacity() > 1 << 10 {
                    self.slots = VecDeque::new();
                }
            }
            // The buffer gives back what no held piece needs, once that is
            // half of it.
            Some(front) => {
                let front = front.envelope;
                let free = (front - self.drained) as usize;
                if free * 2 >= self.buf.len() {
                    self.buf.drain(..free);
                    self.buf.shrink_to(self.buf.len() * 2);
                    self.drained = front;
                }
            }
        }
        (envelope, bytes, body_start, count > 1 || tail)
    }
}
