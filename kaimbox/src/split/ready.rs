//! Messages settled and not yet taken, kept compact: their envelopes and
//! bytes in one buffer that grows by doubling, and a small record each.
//! A message is made only when it is taken, so a length let go over many
//! pieces settles them all at once (errors and all, as they are found)
//! without a message object for each.

use crate::Message;
use alloc::collections::VecDeque;
use alloc::vec::Vec;

/// One settled message: the lengths of its envelope and bytes in the
/// buffer, and whether a length joined it.
struct Item {
    envelope: u32,
    bytes: u32,
    by_length: bool,
}

#[derive(Default)]
pub(super) struct Ready {
    buf: Vec<u8>,
    /// Where the first message not taken starts in the buffer.
    start: usize,
    items: VecDeque<Item>,
}

impl Ready {
    /// Keeps a settled message. Its lengths fit a `u32`: a message is at
    /// most the cap, which is at most 4 GiB, and an envelope at most a line.
    pub(super) fn push(&mut self, envelope: &[u8], bytes: &[u8], by_length: bool) {
        self.buf.extend_from_slice(envelope);
        self.buf.extend_from_slice(bytes);
        self.items.push_back(Item {
            envelope: envelope.len() as u32,
            bytes: bytes.len() as u32,
            by_length,
        });
    }

    /// The next message, made now.
    pub(super) fn pop(&mut self) -> Option<Message> {
        let item = self.items.pop_front()?;
        let envelope_end = self.start + item.envelope as usize;
        let end = envelope_end + item.bytes as usize;
        let message = Message {
            envelope: self.buf[self.start..envelope_end].to_vec(),
            bytes: self.buf[envelope_end..end].to_vec(),
            by_length: item.by_length,
        };
        self.start = end;
        if self.items.is_empty() {
            // All taken: a large buffer goes back whole, a small one stays.
            self.buf.clear();
            self.start = 0;
            if self.buf.capacity() > 1 << 16 {
                self.buf = Vec::new();
            }
            if self.items.capacity() > 1 << 10 {
                self.items = VecDeque::new();
            }
        } else if self.start * 2 >= self.buf.len() {
            // Half taken: the front goes, so the buffer holds what waits.
            self.buf.drain(..self.start);
            self.start = 0;
        }
        Some(message)
    }
}
