//! DNS-SD browsing (RFC 6763): a service type's PTR records, each instance's
//! SRV and TXT, each host's addresses.

use crate::cache::{Cache, Insert};
use crate::enc::query_packets;
use crate::msg::{A, AAAA, IN, Message, PTR, QR, Question, RData, Record, SRV, TXT};
use crate::name::Name;
use crate::{Error, Limits};
use alloc::collections::BTreeSet;
use alloc::vec::Vec;
use core::net::IpAddr;

/// One TXT attribute: a key and, if the string had an `=`, a value (possibly
/// empty). A string with no `=` is a boolean attribute.
pub type Attr = (Vec<u8>, Option<Vec<u8>>);

/// Read TXT strings under RFC 6763 section 6: the key is what precedes the first
/// `=` and is printable ASCII other than `=`; an empty string, a string that
/// starts with `=` and a key that is not printable are skipped; of keys that
/// match ignoring case the first counts.
pub fn parse_txt(strings: &[Vec<u8>]) -> Vec<Attr> {
    let mut out: Vec<Attr> = Vec::new();
    for s in strings {
        let (key, value) = match s.iter().position(|b| *b == b'=') {
            Some(i) => (&s[..i], Some(s[i + 1..].to_vec())),
            None => (&s[..], None),
        };
        let printable = key.iter().all(|b| (0x20..=0x7E).contains(b));
        let dup = out.iter().any(|(k, _)| k.eq_ignore_ascii_case(key));
        if !key.is_empty() && printable && !dup {
            out.push((key.to_vec(), value));
        }
    }
    out
}

/// A service instance, resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Instance {
    /// `Name._ipp._tcp.local`; its first label is the instance's name.
    pub name: Name,
    pub host: Name,
    pub port: u16,
    /// IPv4 then IPv6, each in order.
    pub addrs: Vec<IpAddr>,
    pub txt: Vec<Attr>,
}

impl Instance {
    /// The value of a TXT key (ignoring case): `None` if absent, `Some(None)` for a
    /// boolean attribute.
    pub fn attr(&self, key: &str) -> Option<Option<&[u8]>> {
        let k = key.as_bytes();
        self.txt
            .iter()
            .find(|(a, _)| a.eq_ignore_ascii_case(k))
            .map(|(_, v)| v.as_deref())
    }
}

/// Browses one service type, such as `_ipp._tcp.local`, or one of its subtypes,
/// such as `_universal._sub._ipp._tcp.local`: the PTR query and answers use the
/// name given, and the instances are always named under the base type.
#[derive(Clone, Debug)]
pub struct Browser {
    service: Name,
    base: Name,
    cache: Cache,
    lim: Limits,
    /// The PTR question's own schedule: 1 s, 2 s, 4 s and so on up to an hour
    /// (RFC 6762 5.2), never started over.
    ptr_at: u64,
    ptr_int: u64,
    /// The schedule of the questions about what is missing (SRV, TXT, addresses):
    /// it starts over when something becomes missing after nothing was, and backs
    /// off to a minute.
    miss_at: u64,
    miss_int: u64,
    /// Nothing was missing when last looked.
    complete: bool,
    rot: usize,
    last_query: Option<u64>,
    refused: u64,
    skipped: u64,
    work: u64,
}

const MAX_INTERVAL: u64 = 3_600_000;
const MAX_MISS_INTERVAL: u64 = 60_000;
/// Questions about what is missing in one round; the rest wait for the next.
const MISSING_PER_ROUND: usize = 128;

impl Browser {
    pub fn new(service: &Name, lim: Limits) -> Result<Browser, Error> {
        if service.is_root() {
            return Err(Error::BadName);
        }
        // `Sub._sub.Base`: the instances are `Name.Base`, not `Name.Sub._sub.Base`.
        let is_sub = service.label_count() >= 3
            && service
                .labels()
                .nth(1)
                .is_some_and(|l| l.eq_ignore_ascii_case(b"_sub"));
        let base = if is_sub {
            service.skip(2)
        } else {
            service.clone()
        };
        Ok(Browser {
            service: service.clone(),
            base,
            cache: Cache::new(lim),
            lim,
            ptr_at: 0,
            ptr_int: 1000,
            miss_at: 0,
            miss_int: 1000,
            complete: true,
            rot: 0,
            last_query: None,
            refused: 0,
            skipped: 0,
            work: 0,
        })
    }

    pub fn cache(&self) -> &Cache {
        &self.cache
    }

    /// Records dropped because a cap was full.
    pub fn refused(&self) -> u64 {
        self.refused
    }

    /// Questions left out of queries because they cannot fit a packet even alone
    /// (a question is at most 259 bytes, so `max_packet` of 271 or more has none).
    pub fn skipped(&self) -> u64 {
        self.skipped
    }

    /// Records looked at and set entries built by [`Browser::handle`] so far (the
    /// cache's own count is [`Cache::work`]).
    pub fn work(&self) -> u64 {
        self.work
    }

    fn is_instance(&self, n: &Name) -> bool {
        n.label_count() == self.base.label_count() + 1 && n.ends_with(&self.base)
    }

    /// The instances with a live PTR (the cache holds each only once).
    fn ptr_targets(&self, now: u64) -> Vec<&Name> {
        let mut v = Vec::new();
        for (r, _) in self.cache.get(now, &self.service, PTR) {
            if let RData::Ptr(t) = &r.data {
                v.push(t);
            }
        }
        v
    }

    fn srv_targets(&self, now: u64, inst: &Name) -> Vec<(&Name, u16)> {
        let mut v = Vec::new();
        for (r, _) in self.cache.get(now, inst, SRV) {
            if let RData::Srv { port, target, .. } = &r.data {
                v.push((target, *port));
            }
        }
        v
    }

    /// Take in a packet from the network (its source is the caller's to check:
    /// port 5353 and on-link). A query, or a response with an error, is ignored
    /// before it is read. In a response only what answers this browser is kept,
    /// and only what a PTR for an instance leads to: its SRV and TXT, then its
    /// host's addresses. Returns how many records were kept; a cap that was
    /// full is counted in [`Browser::refused`] and reported once everything else
    /// was taken. A packet that does not parse changes nothing.
    ///
    /// The sets of instances and hosts are built once per packet, so a record
    /// costs a lookup and a scan of the few records under its name.
    pub fn handle(&mut self, now: u64, pkt: &[u8]) -> Result<usize, Error> {
        if let [_, _, hi, lo, ..] = pkt {
            let flags = u16::from_be_bytes([*hi, *lo]);
            if flags & QR == 0 || flags >> 11 & 0xF != 0 || flags & 0xF != 0 {
                return Ok(0);
            }
        }
        let msg = Message::parse(pkt, &self.lim)?;
        self.work += self.cache.expire(now) as u64;
        let recs = || {
            msg.answers
                .iter()
                .chain(&msg.additional)
                .filter(|r| r.class == IN)
        };
        let (mut taken, mut err, mut stored) = (0, None, false);
        let mut refuse = |this: &mut Browser, e: Error| {
            this.refused += 1;
            err.get_or_insert(e);
        };
        let mut insts: BTreeSet<Vec<u8>> =
            self.ptr_targets(now).iter().map(|t| t.canon()).collect();
        self.work += insts.len() as u64;
        for r in recs() {
            self.work += 1;
            let RData::Ptr(t) = &r.data else { continue };
            if !r.name.same(&self.service) || !self.is_instance(t) {
                continue;
            }
            let c = t.canon();
            if !insts.contains(&c) && insts.len() >= self.lim.max_instances {
                refuse(self, Error::TooMany);
                continue;
            }
            // PTR sets are shared: a flush bit on one must not clear the rest.
            let done = if r.cache_flush {
                self.cache.insert(
                    now,
                    &Record {
                        cache_flush: false,
                        ..r.clone()
                    },
                )
            } else {
                self.cache.insert(now, r)
            };
            match done {
                Ok(Insert::Stored) => {
                    (taken, stored) = (taken + 1, true);
                    insts.insert(c);
                }
                Ok(_) => taken += 1,
                Err(e) => refuse(self, e),
            }
        }
        for r in recs() {
            self.work += 1;
            if !matches!(r.data, RData::Srv { .. } | RData::Txt(_)) || !self.is_instance(&r.name) {
                continue;
            }
            if !insts.contains(&r.name.canon()) {
                continue;
            }
            match self.cache.insert_capped(now, r, self.lim.max_rr_per_name) {
                Ok(i) => {
                    taken += 1;
                    stored |= i == Insert::Stored;
                }
                Err(e) => refuse(self, e),
            }
        }
        let mut hosts = BTreeSet::new();
        for i in self.ptr_targets(now) {
            hosts.extend(self.srv_targets(now, i).iter().map(|(h, _)| h.canon()));
        }
        self.work += hosts.len() as u64;
        for r in recs() {
            self.work += 1;
            if !matches!(r.data, RData::A(_) | RData::Aaaa(_)) || !hosts.contains(&r.name.canon()) {
                continue;
            }
            match self.cache.insert_capped(now, r, self.lim.max_rr_per_name) {
                Ok(_) => taken += 1,
                Err(e) => refuse(self, e),
            }
        }
        // Something is missing that was not: ask about it soon, though no sooner than a
        // second after the last query (RFC 6762 5.2), and then back off again.
        if self.complete && stored && !self.missing(now).is_empty() {
            self.complete = false;
            self.miss_int = 1000;
            self.miss_at = self.last_query.map_or(now, |l| l.saturating_add(1000));
        }
        err.map_or(Ok(taken), Err)
    }

    /// Instances with exactly one SRV (and at most one TXT) held. An instance with
    /// two different SRVs or TXTs is in [`Browser::conflicts`] instead, and one
    /// with no SRV yet in [`Browser::pending`].
    pub fn instances(&self, now: u64) -> Vec<Instance> {
        let mut out = Vec::new();
        for inst in self.ptr_targets(now) {
            let srv = self.srv_targets(now, inst);
            let txts = self.cache.get(now, inst, TXT);
            let [(host, port)] = srv[..] else { continue };
            if txts.len() > 1 {
                continue;
            }
            let txt = match txts.first().map(|(r, _)| &r.data) {
                Some(RData::Txt(s)) => parse_txt(s),
                _ => Vec::new(),
            };
            let mut addrs: Vec<IpAddr> = Vec::new();
            for (r, _) in self
                .cache
                .get(now, host, A)
                .into_iter()
                .chain(self.cache.get(now, host, AAAA))
            {
                match r.data {
                    RData::A(a) => addrs.push(a.into()),
                    RData::Aaaa(a) => addrs.push(a.into()),
                    _ => {}
                }
            }
            out.push(Instance {
                name: inst.clone(),
                host: host.clone(),
                port,
                addrs,
                txt,
            });
        }
        out
    }

    /// Instances that two different SRVs or TXTs are held for.
    pub fn conflicts(&self, now: u64) -> Vec<Name> {
        let bad =
            |i: &Name| self.srv_targets(now, i).len() > 1 || self.cache.get(now, i, TXT).len() > 1;
        self.ptr_targets(now)
            .into_iter()
            .filter(|i| bad(i))
            .cloned()
            .collect()
    }

    /// Instances with a PTR and no SRV yet.
    pub fn pending(&self, now: u64) -> Vec<Name> {
        let none = |i: &Name| self.srv_targets(now, i).is_empty();
        self.ptr_targets(now)
            .into_iter()
            .filter(|i| none(i))
            .cloned()
            .collect()
    }

    /// The questions about what is missing: the SRV and TXT of an instance without
    /// them, the A and AAAA of a host without them.
    fn missing(&self, now: u64) -> Vec<Question> {
        let q = |name: &Name, qtype| Question {
            name: name.clone(),
            qtype,
            class: IN,
            unicast: false,
        };
        let mut qs = Vec::new();
        for inst in self.ptr_targets(now) {
            let srv = self.srv_targets(now, inst);
            if srv.is_empty() {
                qs.push(q(inst, SRV));
            }
            if self.cache.get(now, inst, TXT).is_empty() {
                qs.push(q(inst, TXT));
            }
            for (host, _) in srv {
                for t in [A, AAAA] {
                    if self.cache.get(now, host, t).is_empty() {
                        qs.push(q(host, t));
                    }
                }
            }
        }
        qs
    }

    /// When to call [`Browser::queries`] next: when the PTR question is due (1 s
    /// after the first, then 2 s, 4 s and so on up to an hour, RFC 6762 5.2), or
    /// when the questions about what is missing are due, or, with nothing missing,
    /// when the first entry held expires (it will be missing then). Not done: the
    /// re-queries at 80% of a TTL, so an entry is asked about only once it is gone.
    pub fn next_query_at(&self, now: u64) -> u64 {
        if !self.missing(now).is_empty() {
            return self.ptr_at.min(self.miss_at);
        }
        self.cache
            .next_expiry()
            .map_or(self.ptr_at, |e| e.min(self.ptr_at))
    }

    /// The query packets to send now, if anything is due (none if nothing is):
    /// the PTR question when its schedule says, and the questions about what is
    /// missing when theirs does (at most 128 a round, the rest in the rounds
    /// after), each with the known answers held (more than half their TTL left).
    /// `unicast` sets the QU bit on the PTR question. Questions fill a packet and
    /// the rest go in the next; one that cannot fit a packet alone is left out and
    /// counted in [`Browser::skipped`].
    pub fn queries(&mut self, now: u64, unicast: bool) -> Vec<Vec<u8>> {
        let missing = self.missing(now);
        if self.complete && !missing.is_empty() {
            (self.miss_int, self.miss_at) = (1000, now);
        }
        self.complete = missing.is_empty();
        let mut qs = Vec::new();
        if now >= self.ptr_at {
            qs.push(Question {
                name: self.service.clone(),
                qtype: PTR,
                class: IN,
                unicast,
            });
            self.ptr_at = now.saturating_add(self.ptr_int);
            self.ptr_int = (self.ptr_int * 2).min(MAX_INTERVAL);
        }
        if !missing.is_empty() && now >= self.miss_at {
            let n = missing.len();
            let start = self.rot % n;
            qs.extend(
                missing
                    .into_iter()
                    .cycle()
                    .skip(start)
                    .take(n.min(MISSING_PER_ROUND)),
            );
            self.rot = self.rot.wrapping_add(MISSING_PER_ROUND);
            self.miss_at = now.saturating_add(self.miss_int);
            self.miss_int = (self.miss_int * 2).min(MAX_MISS_INTERVAL);
        }
        if qs.is_empty() {
            return Vec::new();
        }
        let known: Vec<Record> = qs
            .iter()
            .flat_map(|q| self.cache.known_answers(now, q))
            .collect();
        let out = query_packets(&qs, &known, self.lim.max_packet);
        self.skipped += out.skipped as u64;
        self.last_query = Some(now);
        out.packets
    }

    /// Drop expired entries; how many went.
    pub fn expire(&mut self, now: u64) -> usize {
        self.cache.expire(now)
    }
}
