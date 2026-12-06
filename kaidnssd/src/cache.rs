//! The TTL cache (RFC 6762 section 10).

use crate::msg::{IN, Question, Record};
use crate::name::Name;
use crate::{Error, Limits};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// What an insert did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Insert {
    /// A new entry.
    Stored,
    /// The same record again: its TTL starts over.
    Refreshed,
    /// A TTL of 0 for a record held: it goes in one second (10.1).
    Goodbye,
    /// A TTL of 0 for a record not held.
    Ignored,
}

#[derive(Clone, Debug)]
struct Entry {
    rec: Record,
    received: u64,
    expires: u64,
}

type Key = (Vec<u8>, u16, u16);

/// Records by name, type and class. Times are the caller's milliseconds and must
/// not go backwards. An insert costs the work of finding its key (logarithmic)
/// and scanning the entries under it (at most `max_per_key`); when the cache is
/// full it also sweeps the expired entries (once for each `now`) and, to make room,
/// scans for the entry nearest expiry (at most `max_cache`). [`Cache::work`]
/// counts the entries looked at.
#[derive(Clone, Debug)]
pub struct Cache {
    map: BTreeMap<Key, Vec<Entry>>,
    count: usize,
    lim: Limits,
    swept: Option<u64>,
    work: u64,
}

fn key(name: &Name, rtype: u16, class: u16) -> Key {
    (name.canon(), rtype, class)
}

impl Cache {
    pub fn new(lim: Limits) -> Cache {
        Cache {
            map: BTreeMap::new(),
            count: 0,
            lim,
            swept: None,
            work: 0,
        }
    }

    /// Entries held, live or not yet expired.
    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Entries looked at by inserts and sweeps so far.
    pub fn work(&self) -> u64 {
        self.work
    }

    /// Take a record in. A record with the cache-flush bit first drops the others
    /// of its name, type and class that arrived more than a second ago (10.2).
    /// When there is no room, the entry nearest expiry goes if it expires before
    /// this one would, else this one is refused with [`Error::CacheFull`].
    pub fn insert(&mut self, now: u64, rec: &Record) -> Result<Insert, Error> {
        let k = key(&rec.name, rec.data.rtype(), rec.class);
        let ttl = u64::from(rec.ttl.min(self.lim.max_ttl));
        if let (true, Some(v)) = (rec.cache_flush, self.map.get_mut(&k)) {
            let before = v.len();
            v.retain(|e| e.received.saturating_add(1000) > now || e.rec.data.same(&rec.data));
            self.work += before as u64;
            self.count -= before - v.len();
        }
        let same = |e: &Entry| e.rec.data.same(&rec.data);
        let held = self
            .map
            .get_mut(&k)
            .and_then(|v| v.iter_mut().find(|e| same(e)));
        if let Some(e) = held {
            if ttl == 0 {
                e.expires = e.expires.min(now.saturating_add(1000));
                return Ok(Insert::Goodbye);
            }
            *e = Entry {
                rec: rec.clone(),
                received: now,
                expires: now.saturating_add(ttl * 1000),
            };
            return Ok(Insert::Refreshed);
        }
        if ttl == 0 {
            return Ok(Insert::Ignored);
        }
        let expires = now.saturating_add(ttl * 1000);
        // Make room under this key, then in the cache.
        if let Some(v) = self.map.get_mut(&k) {
            let before = v.len();
            v.retain(|e| e.expires > now);
            self.work += before as u64;
            self.count -= before - v.len();
        }
        if self.map.get(&k).map_or(0, Vec::len) >= self.lim.max_per_key
            && !self.evict(Some(&k), expires)
        {
            return Err(Error::CacheFull);
        }
        if self.count >= self.lim.max_cache {
            if self.swept != Some(now) {
                self.expire(now);
            }
            if self.count >= self.lim.max_cache && !self.evict(None, expires) {
                return Err(Error::CacheFull);
            }
        }
        let e = Entry {
            rec: rec.clone(),
            received: now,
            expires,
        };
        self.map.entry(k).or_default().push(e);
        self.count += 1;
        Ok(Insert::Stored)
    }

    /// Drop the entry nearest expiry (of one key, or of all) if it expires before
    /// `before`.
    fn evict(&mut self, only: Option<&Key>, before: u64) -> bool {
        let mut best: Option<(u64, &Key, usize)> = None;
        let mut seen = 0u64;
        for (k, v) in &self.map {
            if only.is_some_and(|o| o != k) {
                continue;
            }
            for (i, e) in v.iter().enumerate() {
                seen += 1;
                if best.is_none_or(|b| e.expires < b.0) {
                    best = Some((e.expires, k, i));
                }
            }
        }
        self.work += seen;
        let Some((exp, k, i)) = best.map(|(e, k, i)| (e, k.clone(), i)) else {
            return false;
        };
        if exp >= before {
            return false;
        }
        let v = self.map.get_mut(&k).expect("the key was just found");
        v.remove(i);
        if v.is_empty() {
            self.map.remove(&k);
        }
        self.count -= 1;
        true
    }

    /// Drop what has expired; how many entries went.
    pub fn expire(&mut self, now: u64) -> usize {
        let before = self.count;
        self.work += before as u64;
        self.map.retain(|_, v| {
            v.retain(|e| e.expires > now);
            !v.is_empty()
        });
        self.count = self.map.values().map(Vec::len).sum();
        self.swept = Some(now);
        before - self.count
    }

    /// The live records for a name, type and class, each with its TTL left in
    /// seconds (rounded up, and never 0 for a live record).
    pub fn get(&self, now: u64, name: &Name, rtype: u16) -> Vec<(&Record, u32)> {
        let Some(v) = self.map.get(&key(name, rtype, IN)) else {
            return Vec::new();
        };
        v.iter()
            .filter(|e| e.expires > now)
            .map(|e| (&e.rec, (e.expires - now).div_ceil(1000) as u32))
            .collect()
    }

    /// The records to list as known answers to `q`: those with more than half
    /// their TTL left (RFC 6762 7.1), carrying the TTL left.
    pub fn known_answers(&self, now: u64, q: &Question) -> Vec<Record> {
        let types = if q.qtype == crate::msg::ANY {
            [1, 12, 16, 28, 33].as_slice()
        } else {
            &[q.qtype]
        };
        let mut out = Vec::new();
        for t in types {
            let Some(v) = self.map.get(&key(&q.name, *t, q.class)) else {
                continue;
            };
            for e in v.iter().filter(|e| e.expires > now) {
                let (left, whole) = (
                    e.expires.saturating_sub(now),
                    e.expires.saturating_sub(e.received),
                );
                if left.saturating_mul(2) > whole {
                    out.push(Record {
                        ttl: left.div_ceil(1000) as u32,
                        ..e.rec.clone()
                    });
                }
            }
        }
        out
    }
}
