//! The `Content-Length` hold. Pieces wait here, in order, in one buffer with
//! a small record each, while the first one's length may join it to those
//! after it.
//!
//! The first held piece settles when its length can be judged: its body
//! ends `length` bytes (as read) after it starts, and a binary search over
//! the held pieces' running ends finds whether a piece ends exactly there.
//! If one does, and the joined text is within the message cap, the pieces
//! to it are one message. If the length falls inside a piece, or the file
//! ends first, the first piece is a message alone, and the next one
//! settles the same way by its own length. If the joined text would pass
//! the cap: in mboxcl a message alone; in mboxcl2 a message too large.
//! While the length reaches past the pieces read so far, they wait. At the
//! end of the file, a length may also end with the last line, a blank one
//! the `From ` rule took as a separator's: a body that ends in a blank line.
//!
//! So each piece is pushed once, taken once, and searched for once: the
//! work is linear in the pieces (each search logarithmic), never a re-sum of
//! what is held.
//!
//! Each piece is judged as it arrives, so the hold only ever keeps the
//! pieces under one waiting length, and those it lets go settle at once
//! into the reader's compact store of messages not yet taken.
//!
//! What is held is judged only by its text: a waiting length is let go
//! once the joined text passes the message cap (in mboxcl2 that is a
//! message too large: a length that reaches more than the cap into the mail
//! after it fails the file, since which pieces it would have been cannot be
//! told in bounded memory without reading a body's envelope lines as
//! messages).
//! The memory a read holds is bounded by these terms, with `cap` the
//! message cap, `line` the line cap and `piece` the piece being added (its
//! envelope line and its text, at most `line + cap`):
//!
//! - the records: a [`Slot`] of [`size_of::<Slot>()`](Slot) bytes for each
//!   piece of at least 23 bytes, so about 2.43 times `cap`;
//! - the buffer: the held text (up to `cap`), the undrained front (pieces
//!   taken and not yet drained, up to as much again, since it drains once it
//!   is half the buffer) and the piece being added: up to `2 * cap + piece`;
//! - a joined message, built once at its exact size: up to `cap`;
//! - the message being read, whose bytes grow by doubling: up to `2 * cap`;
//! - the line being read: up to `2 * line`;
//! - the messages settled and not yet taken (the reader's `Ready`): a caller
//!   taking them as they come keeps them small, but one push can settle all
//!   that is held at once, so within one push they are up to `2 * (cap +
//!   chunk)`, the doubling of their buffer included.
//!
//! The sum is 9.43 times `cap` plus `piece`, `2 * line` and twice the chunk;
//! the worst shapes found (a lying length over tiny pieces and then a message
//! of the cap, with a 1 MiB envelope line) peak at 8.9 times
//! `cap`. The buffer and the records give their room back as they drain, and
//! the buffer all of it, past 64 KiB, once nothing is held.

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

pub(super) struct Hold {
    /// The message cap, and the most records the hold ever needs: a piece is
    /// at least 23 bytes of text, so no more than `cap / 23 + 1` fit.
    max_text: usize,
    max_slots: usize,
    /// A length whose joined text passes the cap is an error, not a split
    /// (mboxcl2, whose bodies are not quoted).
    refuse_over: bool,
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

/// Why the hold refused a file: a length that joins past the cap.
pub(super) struct TooLarge;

impl Hold {
    pub(super) fn new(max_text: usize, refuse_over: bool) -> Self {
        Hold {
            max_text,
            max_slots: max_text / 23 + 1,
            refuse_over,
            buf: Vec::new(),
            drained: 0,
            slots: VecDeque::new(),
            raw: 0,
            steps: 0,
        }
    }

    pub(super) fn len(&self) -> usize {
        self.slots.len()
    }

    fn at(&self) -> u64 {
        self.drained + self.buf.len() as u64
    }

    pub(super) fn push(&mut self, piece: Piece) {
        self.steps += 1;
        let envelope = self.at();
        // The buffer doubles as it grows, but never past twice the cap and
        // the piece being added: its length includes the undrained front
        // (pieces taken, not yet drained), up to as much as is held, so a
        // clamp at cap + piece would be a growth of one piece per push.
        let need = piece.envelope.len() + piece.data.len();
        if self.buf.len() + need > self.buf.capacity() {
            let cap = self.buf.capacity();
            let want = (cap * 2)
                .min(2 * self.max_text + need)
                .max(self.buf.len() + need);
            self.buf.reserve_exact(want - self.buf.len());
        }
        self.buf.extend_from_slice(&piece.envelope);
        self.buf.extend_from_slice(&piece.data);
        self.raw += piece.sep_raw + piece.data_raw;
        // Records double as they grow, but never past what the cap can hold.
        if self.slots.len() == self.slots.capacity() {
            let len = self.slots.len();
            let want = (len * 2).max(16).min(self.max_slots).max(len + 1);
            self.slots.reserve_exact(want - len);
        }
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
    pub(super) fn next(&mut self, at_end: bool) -> Option<Result<Settled, TooLarge>> {
        let max_text = self.max_text;
        let refuse = self.refuse_over;
        let first = self.slots.front()?;
        let target = (first.length != NONE64)
            .then_some(first.length)
            .filter(|&length| first.body_start != NONE32 && u64::from(first.body_raw) < length)
            .and_then(|length| first.raw_body.checked_add(length));
        let Some(target) = target else {
            return Some(Ok(self.take(1, false)));
        };
        let last = self.slots.len() - 1;
        let end = &self.slots[last];
        if end.raw_end < target {
            // The length ends with the file's last line, a blank one.
            if at_end && end.raw_end + u64::from(end.tail) == target {
                let joined = self.joined(last) + 1;
                return Some(match joined <= max_text {
                    true => Ok(self.take(last + 1, true)),
                    false if refuse => Err(TooLarge),
                    false => Ok(self.take(1, false)),
                });
            }
            let over = self.joined(last) > max_text;
            // It reaches past what is read: wait, unless the file ended or
            // the joined text is past the cap.
            if !at_end && !over {
                return None;
            }
            // In mboxcl2 a body past the cap is a message too large, not
            // pieces to split it into.
            if over && refuse {
                return Some(Err(TooLarge));
            }
            return Some(Ok(self.take(1, false)));
        }
        let mut compared = 0;
        let found = self.slots.binary_search_by(|s| {
            compared += 1;
            s.raw_end.cmp(&target)
        });
        self.steps += compared;
        Some(match found {
            Ok(at) if self.joined(at) <= max_text => Ok(self.take(at + 1, false)),
            Ok(_) if refuse => Err(TooLarge),
            // Too long, or the length falls inside a piece.
            _ => Ok(self.take(1, false)),
        })
    }

    /// Takes the first `count` held pieces off as one message, with the
    /// file's last blank line put back when `tail`.
    fn take(&mut self, count: usize, tail: bool) -> Settled {
        self.steps += count as u64;
        let size = self.joined(count - 1) + usize::from(tail);
        let first = &self.slots[0];
        let envelope = self.bytes(first.envelope, first.data()).to_vec();
        let mut bytes = Vec::with_capacity(size);
        bytes.extend_from_slice(self.bytes(first.data(), first.end()));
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
        // Records go back as they drain: a release settles many at once.
        if self.slots.capacity() > 64 && self.slots.len() < self.slots.capacity() / 4 {
            self.slots.shrink_to(self.slots.len() * 2);
        }

        match self.slots.front() {
            // Nothing held: a large buffer goes back whole, a small one is
            // kept for the next.
            None => {
                self.drained = self.at();
                self.buf.clear();
                if self.buf.capacity() > 1 << 16 {
                    self.buf = Vec::new();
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
