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

/// Records by name, type and class. Times are the caller's milliseconds. An
/// operation costs the work of finding its key (logarithmic) and scanning the
/// entries under it (at most `max_per_key`); [`Cache::expire`] scans them all.
#[derive(Clone, Debug)]
pub struct Cache {
    map: BTreeMap<Key, Vec<Entry>>,
    count: usize,
    lim: Limits,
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
        }
    }

    /// Entries held, live or not yet expired.
    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Take a record in. A record with the cache-flush bit first drops the others
    /// of its name, type and class that arrived more than a second ago (10.2).
    pub fn insert(&mut self, now: u64, rec: &Record) -> Result<Insert, Error> {
        let k = key(&rec.name, rec.data.rtype(), rec.class);
        let ttl = u64::from(rec.ttl.min(self.lim.max_ttl));
        if let (true, Some(v)) = (rec.cache_flush, self.map.get_mut(&k)) {
            let before = v.len();
            v.retain(|e| e.received.saturating_add(1000) > now || e.rec.data.same(&rec.data));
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
        if self.count >= self.lim.max_cache {
            self.expire(now);
        }
        let per = self.map.get(&k).map_or(0, Vec::len);
        if self.count >= self.lim.max_cache || per >= self.lim.max_per_key {
            return Err(Error::CacheFull);
        }
        let e = Entry {
            rec: rec.clone(),
            received: now,
            expires: now.saturating_add(ttl * 1000),
        };
        self.map.entry(k).or_default().push(e);
        self.count += 1;
        Ok(Insert::Stored)
    }

    /// Drop what has expired; how many entries went.
    pub fn expire(&mut self, now: u64) -> usize {
        let before = self.count;
        self.map.retain(|_, v| {
            v.retain(|e| e.expires > now);
            !v.is_empty()
        });
        self.count = self.map.values().map(Vec::len).sum();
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
                let (left, whole) = (e.expires - now, e.expires - e.received);
                if left * 2 > whole {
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
