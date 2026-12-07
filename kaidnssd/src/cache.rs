//! The TTL cache (RFC 6762 section 10).

use crate::msg::{IN, Question, Record};
use crate::name::Name;
use crate::{Error, Limits};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::cell::Cell;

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
    seq: u64,
}

type Key = (Vec<u8>, u16, u16);

/// Records by name, type and class. Times are the caller's milliseconds and must
/// not go backwards.
///
/// Entries are also kept in order of expiry, so an insert costs a lookup of its
/// key, a scan of the few entries under it (at most the per-name cap), and, only
/// when the cache is full, a look at the entry nearest expiry (a record that
/// would not outlive it is refused at once). Sweeping costs what it removes.
/// [`Cache::work`] counts the entries scanned by inserts and [`Cache::visits`]
/// those looked at by reads.
#[derive(Clone, Debug)]
pub struct Cache {
    map: BTreeMap<Key, Vec<Entry>>,
    order: BTreeMap<(u64, u64), Key>,
    count: usize,
    lim: Limits,
    seq: u64,
    work: u64,
    visits: Cell<u64>,
}

fn key(name: &Name, rtype: u16, class: u16) -> Key {
    (name.canon(), rtype, class)
}

impl Cache {
    pub fn new(lim: Limits) -> Cache {
        Cache {
            map: BTreeMap::new(),
            order: BTreeMap::new(),
            count: 0,
            lim,
            seq: 0,
            work: 0,
            visits: Cell::new(0),
        }
    }

    /// Entries held, live or not yet swept.
    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Entries scanned by inserts and sweeps so far.
    pub fn work(&self) -> u64 {
        self.work
    }

    /// Entries looked at by [`Cache::get`] and [`Cache::known_answers`] so far.
    pub fn visits(&self) -> u64 {
        self.visits.get()
    }

    /// When the first entry expires (live or not).
    pub fn next_expiry(&self) -> Option<u64> {
        self.order.keys().next().map(|(e, _)| *e)
    }

    fn drop_entry(&mut self, k: &Key, seq: u64) {
        let Some(v) = self.map.get_mut(k) else { return };
        self.work += v.len() as u64;
        if let Some(i) = v.iter().position(|e| e.seq == seq) {
            let e = v.remove(i);
            self.order.remove(&(e.expires, e.seq));
            self.count -= 1;
        }
        if v.is_empty() {
            self.map.remove(k);
        }
    }

    /// Drop the entries under `k` for which `gone` holds.
    fn drop_where(&mut self, k: &Key, gone: impl Fn(&Entry) -> bool) {
        let Some(v) = self.map.get(k) else { return };
        self.work += v.len() as u64;
        let seqs: Vec<u64> = v.iter().filter(|e| gone(e)).map(|e| e.seq).collect();
        for s in seqs {
            self.drop_entry(k, s);
        }
    }

    /// Take a record in; see [`Cache::insert_capped`] with the per-key cap.
    pub fn insert(&mut self, now: u64, rec: &Record) -> Result<Insert, Error> {
        self.insert_capped(now, rec, self.lim.max_per_key)
    }

    /// Take a record in. A record with the cache-flush bit first drops the others
    /// of its name, type and class that arrived more than a second ago (10.2),
    /// and only then is the room under that name counted against `cap`. When
    /// there is no room under the name or in the cache, the entry nearest expiry
    /// goes if it expires before this one would, else this one is refused with
    /// [`Error::CacheFull`].
    pub fn insert_capped(&mut self, now: u64, rec: &Record, cap: usize) -> Result<Insert, Error> {
        let k = key(&rec.name, rec.data.rtype(), rec.class);
        let ttl = u64::from(rec.ttl.min(self.lim.max_ttl));
        if rec.cache_flush {
            self.drop_where(&k, |e| {
                e.received.saturating_add(1000) <= now && !e.rec.data.same(&rec.data)
            });
        }
        let held = self
            .map
            .get(&k)
            .and_then(|v| v.iter().find(|e| e.rec.data.same(&rec.data)));
        if let Some(seq) = held.map(|e| e.seq) {
            let e = self
                .map
                .get_mut(&k)
                .and_then(|v| v.iter_mut().find(|e| e.seq == seq))
                .expect("held");
            self.order.remove(&(e.expires, e.seq));
            let result = if ttl == 0 {
                e.expires = e.expires.min(now.saturating_add(1000));
                Insert::Goodbye
            } else {
                *e = Entry {
                    rec: rec.clone(),
                    received: now,
                    expires: now.saturating_add(ttl * 1000),
                    seq,
                };
                Insert::Refreshed
            };
            self.order.insert((e.expires, seq), k);
            return Ok(result);
        }
        if ttl == 0 {
            return Ok(Insert::Ignored);
        }
        let expires = now.saturating_add(ttl * 1000);
        self.drop_where(&k, |e| e.expires <= now);
        if self.map.get(&k).map_or(0, Vec::len) >= cap {
            // Make room under this name by dropping what expires first.
            let nearest = self
                .map
                .get(&k)
                .and_then(|v| v.iter().min_by_key(|e| e.expires))
                .map(|e| (e.expires, e.seq));
            match nearest {
                Some((exp, seq)) if exp < expires => self.drop_entry(&k, seq),
                _ => return Err(Error::CacheFull), // (a cap of 0 has none to drop)
            }
        }
        self.expire(now);
        if self.count >= self.lim.max_cache {
            let nearest = self
                .order
                .first_key_value()
                .filter(|((e, _), _)| *e < expires);
            let Some((seq, nk)) = nearest.map(|((_, s), k)| (*s, k.clone())) else {
                self.work += 1;
                return Err(Error::CacheFull);
            };
            self.drop_entry(&nk, seq);
        }
        self.seq += 1;
        let seq = self.seq;
        self.order.insert((expires, seq), k.clone());
        self.map.entry(k).or_default().push(Entry {
            rec: rec.clone(),
            received: now,
            expires,
            seq,
        });
        self.count += 1;
        Ok(Insert::Stored)
    }

    /// Drop what has expired; how many entries went. It costs what it removes.
    pub fn expire(&mut self, now: u64) -> usize {
        let mut removed = 0;
        while let Some((&(exp, seq), _)) = self.order.first_key_value() {
            if exp > now {
                break;
            }
            let k = self.order.get(&(exp, seq)).cloned().expect("just seen");
            self.drop_entry(&k, seq);
            removed += 1;
        }
        self.work += removed as u64;
        removed
    }

    /// The live records for a name, type and class, each with its TTL left in
    /// seconds (rounded up, and never 0 for a live record).
    pub fn get(&self, now: u64, name: &Name, rtype: u16) -> Vec<(&Record, u32)> {
        let Some(v) = self.map.get(&key(name, rtype, IN)) else {
            self.visits.set(self.visits.get() + 1);
            return Vec::new();
        };
        self.visits.set(self.visits.get() + 1 + v.len() as u64);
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
            self.visits.set(self.visits.get() + v.len() as u64);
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
