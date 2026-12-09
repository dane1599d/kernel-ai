//! An [`Area`]: the partitions of one kind of storage, the documents attached
//! to them, and the events queued for those documents.

use crate::budget::Budget;
use crate::{Doc, Error, Limits, StorageKey};
use alloc::collections::{BTreeMap, VecDeque};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::ops::Bound::{Excluded, Unbounded};

/// A key or a value. Shared, so an event to many documents copies none of it.
pub(crate) type Units = Arc<[u16]>;

/// One partition's map, with the code units it holds.
#[derive(Clone, Default)]
pub(crate) struct Partition {
    pub(crate) map: BTreeMap<Units, Units>,
    pub(crate) units: usize,
    /// The last key `key(n)` gave, and its `n`, so a loop over `key(0)`,
    /// `key(1)` and so on costs one step each, not a walk from the start.
    cursor: RefCell<Option<(usize, Units)>>,
}

impl Partition {
    fn key(&self, n: usize) -> Option<&[u16]> {
        let len = self.map.len();
        if n >= len {
            return None;
        }
        let mut cursor = self.cursor.borrow_mut();
        let near = match &*cursor {
            Some((m, k)) if *m == n => self.map.get_key_value(&**k),
            Some((m, k)) if m.checked_add(1) == Some(n) => self
                .map
                .range::<[u16], _>((Excluded(&**k), Unbounded))
                .next(),
            Some((m, k)) if n.checked_add(1) == Some(*m) => self
                .map
                .range::<[u16], _>((Unbounded, Excluded(&**k)))
                .next_back(),
            _ => None,
        };
        let (found, _) = match near {
            Some(kv) => kv,
            None if n < len / 2 => self.map.iter().nth(n)?,
            None => self.map.iter().nth_back(len - 1 - n)?,
        };
        *cursor = Some((n, found.clone()));
        Some(found)
    }
}

/// A storage event, as a document other than the writer sees it: `key` is
/// `None` after a clear, `old` is `None` for a new key, and `new` is `None`
/// after a removal or a clear.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub key: Option<Arc<[u16]>>,
    pub old: Option<Arc<[u16]>>,
    pub new: Option<Arc<[u16]>>,
    /// The writer's URL when it wrote, as the caller tagged the write: the
    /// StorageEvent's `url`, which can't be rebuilt when the event is drained.
    pub url: Arc<str>,
}

impl Event {
    /// The code units the event keeps alive.
    fn units(&self) -> usize {
        [&self.key, &self.old, &self.new]
            .iter()
            .map(|u| u.as_ref().map_or(0, |u| u.len()))
            .sum()
    }
}

/// What [`Area::drain`] hands a document.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Drained {
    /// The events, oldest first.
    pub events: VecDeque<Event>,
    /// The events dropped since the last drain because the queue was full.
    pub missed: u64,
}

struct Attached<K> {
    partition: K,
    queued: Drained,
    /// The code units the queued events keep alive, held to twice the quota.
    units: usize,
}

/// One kind of storage (localStorage or sessionStorage): its partitions, keyed
/// by the caller's `K`, and the documents that use them.
pub struct Area<K: StorageKey> {
    limits: Limits,
    pub(crate) parts: BTreeMap<K, Partition>,
    /// What each site and the whole area hold.
    pub(crate) budget: Budget<K::Site>,
    docs: BTreeMap<Doc, Attached<K>>,
    /// The documents attached to each partition, so an event costs one step
    /// per document that gets it, not one per document attached anywhere.
    watchers: BTreeMap<K, Vec<Doc>>,
}

impl<K: StorageKey> Area<K> {
    /// An empty area. The quota and the entry cap are held to `u32::MAX`, as
    /// the byte form counts in `u32`.
    pub fn new(mut limits: Limits) -> Self {
        limits.quota = limits.quota.min(u32::MAX as usize);
        limits.max_entries = limits.max_entries.min(u32::MAX as usize);
        Area {
            limits,
            parts: BTreeMap::new(),
            budget: Budget::default(),
            docs: BTreeMap::new(),
            watchers: BTreeMap::new(),
        }
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// Attaches `doc` to `partition`. A document already attached elsewhere
    /// is moved, and its queued events are dropped. Attaching it again to its
    /// own partition changes nothing.
    pub fn attach(&mut self, doc: Doc, partition: K) -> Result<(), Error> {
        match self.docs.get(&doc) {
            Some(a) if a.partition == partition => return Ok(()),
            None if self.docs.len() >= self.limits.max_documents => {
                return Err(Error::TooManyDocuments);
            }
            _ => {}
        }
        self.detach(doc);
        self.watchers
            .entry(partition.clone())
            .or_default()
            .push(doc);
        let queued = Drained::default();
        self.docs.insert(
            doc,
            Attached {
                partition,
                queued,
                units: 0,
            },
        );
        Ok(())
    }

    /// Detaches `doc`, dropping its queued events. Whether it was attached.
    pub fn detach(&mut self, doc: Doc) -> bool {
        let Some(gone) = self.docs.remove(&doc) else {
            return false;
        };
        if let Some(list) = self.watchers.get_mut(&gone.partition) {
            list.retain(|d| *d != doc);
            if list.is_empty() {
                self.watchers.remove(&gone.partition);
            }
        }
        true
    }

    fn partition_of(&self, doc: Doc) -> Result<&K, Error> {
        self.docs
            .get(&doc)
            .map(|a| &a.partition)
            .ok_or(Error::NoDocument)
    }

    fn part(&self, doc: Doc) -> Result<Option<&Partition>, Error> {
        Ok(self.parts.get(self.partition_of(doc)?))
    }

    /// `getItem`.
    pub fn get(&self, doc: Doc, key: &[u16]) -> Result<Option<&[u16]>, Error> {
        Ok(self.part(doc)?.and_then(|p| p.map.get(key)).map(|v| &**v))
    }

    /// `key(n)`: the `n`th key in code-unit order, or `None` past the end.
    pub fn key(&self, doc: Doc, n: usize) -> Result<Option<&[u16]>, Error> {
        Ok(self.part(doc)?.and_then(|p| p.key(n)))
    }

    /// `length`.
    pub fn length(&self, doc: Doc) -> Result<usize, Error> {
        Ok(self.part(doc)?.map_or(0, |p| p.map.len()))
    }

    /// The code units `partition` holds, of [`Limits::quota`].
    pub fn used(&self, partition: &K) -> usize {
        self.parts.get(partition).map_or(0, |p| p.units)
    }

    /// The code units the whole area holds, of [`Limits::area_quota`].
    pub fn used_total(&self) -> usize {
        self.budget.units()
    }

    /// `setItem`, from `doc` at `url`. Setting the value a key already has
    /// changes nothing and sends no event.
    pub fn set(
        &mut self,
        doc: Doc,
        url: &Arc<str>,
        key: &[u16],
        value: &[u16],
    ) -> Result<(), Error> {
        let partition = self.partition_of(doc)?.clone();
        let limits = self.limits;
        let part = self.parts.get(&partition);
        let found = part.and_then(|p| p.map.get_key_value(key));
        if found.is_some_and(|(_, old)| **old == *value) {
            return Ok(());
        }
        let found = found.map(|(k, old)| (k.clone(), old.clone()));
        let (held, entries) = part.map_or((0, 0), |p| (p.units, p.map.len()));
        // The entry's own units leave the count first, so a value that grows
        // is checked whole, and one that shrinks always fits. Nothing is
        // copied, and no partition started, until the write is known to fit.
        let without = held - found.as_ref().map_or(0, |(k, o)| k.len() + o.len());
        let units = without
            .checked_add(key.len())
            .and_then(|n| n.checked_add(value.len()))
            .filter(|n| *n <= limits.quota);
        let counted = found.is_some() || entries < limits.max_entries;
        let before = part.map(|p| p.units);
        let Some(units) = units
            .filter(|_| counted)
            .filter(|n| self.budget.fits(&limits, &partition, before, Some(*n)))
        else {
            return Err(Error::QuotaExceeded);
        };
        let (key, old) = match found {
            Some((k, old)) => (k, Some(old)),
            None => (Units::from(key), None),
        };
        let value = Units::from(value);
        self.budget.apply(&partition, before, Some(units));
        let part = self.parts.entry(partition.clone()).or_default();
        part.units = units;
        part.map.insert(key.clone(), value.clone());
        if old.is_none() {
            // A new key moves the ones after it, so `key(n)` starts over.
            part.cursor = RefCell::new(None);
        }
        let event = Event {
            key: Some(key),
            old,
            new: Some(value),
            url: url.clone(),
        };
        self.send(&partition, doc, event);
        Ok(())
    }

    /// `removeItem`, from `doc` at `url`. Removing a key that is not there
    /// sends no event.
    pub fn remove(&mut self, doc: Doc, url: &Arc<str>, key: &[u16]) -> Result<(), Error> {
        let partition = self.partition_of(doc)?.clone();
        let Some(part) = self.parts.get_mut(&partition) else {
            return Ok(());
        };
        let Some((key, old)) = part.map.remove_entry(key) else {
            return Ok(());
        };
        let before = part.units;
        part.units -= key.len() + old.len();
        part.cursor = RefCell::new(None);
        let after = (!part.map.is_empty()).then_some(part.units);
        if after.is_none() {
            self.parts.remove(&partition);
        }
        self.budget.apply(&partition, Some(before), after);
        let event = Event {
            key: Some(key),
            old: Some(old),
            new: None,
            url: url.clone(),
        };
        self.send(&partition, doc, event);
        Ok(())
    }

    /// `clear`, from `doc` at `url`. Clearing an empty partition sends no
    /// event.
    pub fn clear(&mut self, doc: Doc, url: &Arc<str>) -> Result<(), Error> {
        let partition = self.partition_of(doc)?.clone();
        if let Some(gone) = self.parts.remove(&partition) {
            self.budget.apply(&partition, Some(gone.units), None);
            let event = Event {
                key: None,
                old: None,
                new: None,
                url: url.clone(),
            };
            self.send(&partition, doc, event);
        }
        Ok(())
    }

    /// Queues `event` for every document of `partition` but `writer`.
    fn send(&mut self, partition: &K, writer: Doc, event: Event) {
        let Some(list) = self.watchers.get(partition) else {
            return;
        };
        let cap = self.limits.max_queued;
        // An event holds at most a key and a value that fit the quota, and the
        // old value, which did too: twice the quota always takes the newest.
        let cap_units = self.limits.quota.saturating_mul(2);
        let units = event.units();
        for doc in list.iter().filter(|d| **d != writer) {
            let Some(attached) = self.docs.get_mut(doc) else {
                continue;
            };
            if cap == 0 {
                attached.queued.missed = attached.queued.missed.saturating_add(1);
                continue;
            }
            while attached.queued.events.len() >= cap || attached.units + units > cap_units {
                let Some(oldest) = attached.queued.events.pop_front() else {
                    break;
                };
                attached.units -= oldest.units();
                attached.queued.missed = attached.queued.missed.saturating_add(1);
            }
            attached.units += units;
            attached.queued.events.push_back(event.clone());
        }
    }

    /// The events queued for `doc`, which are then forgotten.
    pub fn drain(&mut self, doc: Doc) -> Result<Drained, Error> {
        let attached = self.docs.get_mut(&doc).ok_or(Error::NoDocument)?;
        attached.units = 0;
        Ok(core::mem::take(&mut attached.queued))
    }

    /// Clear-Site-Data, or the user's "clear cookies and site data": drops
    /// every partition `matches` picks, and the events queued about them, as
    /// those carry their values. Documents stay attached, and no event is sent.
    /// The number of partitions that held anything.
    ///
    /// What to match is the caller's, as only it knows its key:
    ///
    /// - The `Clear-Site-Data` header clears the response's origin within the
    ///   partition it was fetched in: an origin's storage as a third party
    ///   under other top-level sites is left alone.
    /// - The user's "clear this site" takes every key where either the
    ///   top-level site or the origin's site is that site, so the site's
    ///   storage as a third party goes too.
    pub fn clear_site_data(&mut self, mut matches: impl FnMut(&K) -> bool) -> usize {
        let before = self.parts.len();
        let budget = &mut self.budget;
        self.parts.retain(|k, p| {
            let keep = !matches(k);
            if !keep {
                budget.apply(k, Some(p.units), None);
            }
            keep
        });
        for attached in self.docs.values_mut() {
            if matches(&attached.partition) {
                attached.queued = Drained::default();
                attached.units = 0;
            }
        }
        before - self.parts.len()
    }

    /// The end of a browsing session, for sessionStorage: as
    /// [`clear_site_data`](Self::clear_site_data), and the documents of those
    /// partitions are detached too.
    pub fn end_session(&mut self, mut matches: impl FnMut(&K) -> bool) -> usize {
        let dropped = self.clear_site_data(&mut matches);
        let gone: Vec<Doc> = self
            .docs
            .iter()
            .filter(|(_, a)| matches(&a.partition))
            .map(|(d, _)| *d)
            .collect();
        for doc in gone {
            self.detach(doc);
        }
        dropped
    }

    /// Copies `from` into `to`, replacing what `to` held, for the
    /// sessionStorage a new auxiliary browsing context starts with. Keys and
    /// values are shared, not copied, until either side changes them. No
    /// event is sent.
    pub fn copy(&mut self, from: &K, to: K) -> Result<(), Error> {
        let before = self.parts.get(&to).map(|p| p.units);
        let Some(part) = self.parts.get(from) else {
            self.parts.remove(&to);
            self.budget.apply(&to, before, None);
            return Ok(());
        };
        let after = Some(part.units);
        if !self.budget.fits(&self.limits, &to, before, after) {
            return Err(Error::QuotaExceeded);
        }
        let mut copy = part.clone();
        copy.cursor = RefCell::new(None);
        self.budget.apply(&to, before, after);
        self.parts.insert(to, copy);
        Ok(())
    }
}
