//! The storage events queued for each document, and what they keep alive.
//!
//! Each queue is held to [`Limits::max_queued`] events and to twice the quota
//! in units, plus [`URL_ALLOWANCE`]. All the queues together are held to
//! [`Limits::max_queued_units`], evicting the oldest event first, whichever
//! documents hold it, so documents that never drain can't pin values the
//! partitions have long since dropped.
//!
//! One write's event goes to many documents, but its key, values and URL are
//! shared, so the shared total counts each write once, until its last copy is
//! drained or dropped. Each queue's own cap counts its own copy.

use crate::{Doc, Drained, Event, Limits};
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};

/// What a queue takes beyond twice the quota, for the URL of the event that
/// replaced the largest value: every event of a write within the quota, with
/// a URL of up to 8 KiB, always fits.
pub(crate) const URL_ALLOWANCE: usize = 8 << 10;

#[derive(Default)]
struct Queue {
    events: VecDeque<Event>,
    /// Each event's write, in the order of every write.
    seqs: VecDeque<u64>,
    units: usize,
    missed: u64,
}

/// A write with copies still queued: its units, and how many copies.
struct Live {
    units: usize,
    copies: usize,
}

#[derive(Default)]
pub(crate) struct Queues {
    by_doc: BTreeMap<Doc, Queue>,
    /// The oldest write each queue holds, for the queues that hold any. As
    /// every queue is in write order, the oldest write of all is first here,
    /// and its copies are at the front of each queue that holds one.
    fronts: BTreeSet<(u64, Doc)>,
    live: BTreeMap<u64, Live>,
    /// The units of every write in `live`.
    total: usize,
    next: u64,
}

impl Queues {
    pub(crate) fn total(&self) -> usize {
        self.total
    }

    /// An empty queue for `doc`, which has none.
    pub(crate) fn open(&mut self, doc: Doc) {
        self.by_doc.insert(doc, Queue::default());
    }

    /// Drops `doc`'s queue.
    pub(crate) fn close(&mut self, doc: Doc) {
        self.take(doc);
        self.by_doc.remove(&doc);
    }

    /// One copy of write `seq` is gone.
    fn release(&mut self, seq: u64) {
        let Some(live) = self.live.get_mut(&seq) else {
            return;
        };
        live.copies = live.copies.saturating_sub(1);
        if live.copies == 0 {
            self.total = self.total.saturating_sub(live.units);
            self.live.remove(&seq);
        }
    }

    /// What is queued for `doc`, which is then empty.
    pub(crate) fn take(&mut self, doc: Doc) -> Option<Drained> {
        let q = self.by_doc.get_mut(&doc)?;
        if let Some(seq) = q.seqs.front() {
            self.fronts.remove(&(*seq, doc));
        }
        q.units = 0;
        let seqs = core::mem::take(&mut q.seqs);
        let events = core::mem::take(&mut q.events);
        let missed = core::mem::take(&mut q.missed);
        for seq in seqs {
            self.release(seq);
        }
        Some(Drained { events, missed })
    }

    /// Drops `doc`'s oldest event, counting it missed. Whether there was one.
    fn pop(&mut self, doc: Doc) -> bool {
        let Some(q) = self.by_doc.get_mut(&doc) else {
            return false;
        };
        let (Some(gone), Some(seq)) = (q.events.pop_front(), q.seqs.pop_front()) else {
            return false;
        };
        self.fronts.remove(&(seq, doc));
        if let Some(next) = q.seqs.front() {
            self.fronts.insert((*next, doc));
        }
        q.units = q.units.saturating_sub(gone.units());
        q.missed = q.missed.saturating_add(1);
        self.release(seq);
        true
    }

    /// A number for the next write, in write order.
    pub(crate) fn begin(&mut self) -> u64 {
        let seq = self.next;
        self.next += 1;
        seq
    }

    /// Queues `event`, of write `seq`, for `doc`. That queue's oldest events
    /// are dropped until it fits; then, for a write's first copy, the oldest
    /// writes of any queue until the shared total fits. An event too large
    /// for either cap on its own is counted missed and queued nowhere.
    pub(crate) fn push(&mut self, doc: Doc, seq: u64, event: &Event, limits: &Limits) {
        let units = event.units();
        let own_cap = limits.quota.saturating_mul(2).saturating_add(URL_ALLOWANCE);
        let Some(q) = self.by_doc.get_mut(&doc) else {
            return;
        };
        if limits.max_queued == 0 || units > own_cap || units > limits.max_queued_units {
            q.missed = q.missed.saturating_add(1);
            return;
        }
        loop {
            let full = self.by_doc.get(&doc).is_some_and(|q| {
                q.events.len() >= limits.max_queued || q.units.saturating_add(units) > own_cap
            });
            if !full || !self.pop(doc) {
                break;
            }
        }
        if !self.live.contains_key(&seq) {
            while self.total.saturating_add(units) > limits.max_queued_units {
                let Some(&(_, oldest)) = self.fronts.first() else {
                    break;
                };
                if !self.pop(oldest) {
                    // A front with no queue behind it: never so while the
                    // index is kept, but never loop on one either.
                    self.fronts.pop_first();
                }
            }
            self.live.insert(seq, Live { units, copies: 0 });
            self.total = self.total.saturating_add(units);
        }
        if let Some(live) = self.live.get_mut(&seq) {
            live.copies += 1;
        }
        let Some(q) = self.by_doc.get_mut(&doc) else {
            return;
        };
        if q.events.is_empty() {
            self.fronts.insert((seq, doc));
        }
        q.events.push_back(event.clone());
        q.seqs.push_back(seq);
        q.units = q.units.saturating_add(units);
    }
}
