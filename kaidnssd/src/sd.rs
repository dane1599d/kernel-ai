//! DNS-SD browsing (RFC 6763): a service type's PTR records, each instance's
//! SRV and TXT, each host's addresses.

use crate::cache::Cache;
use crate::enc::query_packets;
use crate::msg::{A, AAAA, IN, Message, PTR, Question, RData, Record, SRV, TXT};
use crate::name::Name;
use crate::{Error, Limits};
use alloc::vec;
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

/// Browses one service type, such as `_ipp._tcp.local`.
#[derive(Clone, Debug)]
pub struct Browser {
    service: Name,
    cache: Cache,
    lim: Limits,
    next_at: u64,
    interval: u64,
    refused: u64,
}

const MAX_INTERVAL: u64 = 3_600_000;
const QUESTIONS_PER_PACKET: usize = 16;

impl Browser {
    pub fn new(service: &Name, lim: Limits) -> Result<Browser, Error> {
        if service.is_root() {
            return Err(Error::BadName);
        }
        Ok(Browser {
            service: service.clone(),
            cache: Cache::new(lim),
            lim,
            next_at: 0,
            interval: 1000,
            refused: 0,
        })
    }

    pub fn cache(&self) -> &Cache {
        &self.cache
    }

    /// Records dropped because a cap was full.
    pub fn refused(&self) -> u64 {
        self.refused
    }

    fn is_instance(&self, n: &Name) -> bool {
        n.labels().len() == self.service.labels().len() + 1 && n.ends_with(&self.service)
    }

    fn ptr_targets(&self, now: u64) -> Vec<&Name> {
        let mut v: Vec<&Name> = Vec::new();
        for (r, _) in self.cache.get(now, &self.service, PTR) {
            match &r.data {
                RData::Ptr(t) if !v.iter().any(|o| o.same(t)) => v.push(t),
                _ => {}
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

    /// Take in a packet from the network. A query, or a response with an error, is
    /// ignored. In a response only what answers this browser is kept, and only
    /// what a PTR for an instance leads to: its SRV and TXT, then its host's
    /// addresses. Returns how many records were kept; a cap that was full is
    /// counted in [`Browser::refused`] and reported once everything else was
    /// taken. A packet that does not parse changes nothing.
    pub fn handle(&mut self, now: u64, pkt: &[u8]) -> Result<usize, Error> {
        let msg = Message::parse(pkt, &self.lim)?;
        if !msg.is_response() || msg.opcode() != 0 || msg.rcode() != 0 {
            return Ok(0);
        }
        let recs: Vec<&Record> = msg
            .answers
            .iter()
            .chain(&msg.additional)
            .filter(|r| r.class == IN)
            .collect();
        let (mut taken, mut err) = (0, None);
        for pass in 0..3 {
            for r in &recs {
                let mut r = (*r).clone();
                let keep = match (pass, &r.data) {
                    (0, RData::Ptr(t)) if r.name.same(&self.service) && self.is_instance(t) => {
                        // PTR sets are shared: a flush bit on one must not clear the rest.
                        r.cache_flush = false;
                        let held = self.ptr_targets(now);
                        if held.iter().any(|o| o.same(t)) || held.len() < self.lim.max_instances {
                            Some(true)
                        } else {
                            Some(false) // a new instance past the cap
                        }
                    }
                    (1, RData::Srv { .. } | RData::Txt(_)) => {
                        let known = self.ptr_targets(now).iter().any(|o| o.same(&r.name));
                        (self.is_instance(&r.name) && known).then_some(true)
                    }
                    (2, RData::A(_) | RData::Aaaa(_)) => {
                        let hosted = |i: &Name| {
                            self.srv_targets(now, i)
                                .iter()
                                .any(|(h, _)| h.same(&r.name))
                        };
                        self.ptr_targets(now)
                            .into_iter()
                            .any(hosted)
                            .then_some(true)
                    }
                    _ => None,
                };
                match keep {
                    None => continue,
                    Some(false) => {
                        self.refused += 1;
                        err.get_or_insert(Error::TooMany);
                        continue;
                    }
                    Some(true) => {}
                }
                match self.cache.insert(now, &r) {
                    Ok(_) => taken += 1,
                    Err(e) => {
                        self.refused += 1;
                        err.get_or_insert(e);
                    }
                }
            }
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

    /// When to call [`Browser::queries`] next (1 s after the last, then 2 s, 4 s and
    /// so on up to an hour, RFC 6762 5.2).
    pub fn next_query_at(&self) -> u64 {
        self.next_at
    }

    /// The query packets to send now: the PTR question, then the SRV and TXT
    /// questions of instances missing them and the address questions of hosts
    /// missing them, each with the known answers held (more than half their TTL
    /// left). `unicast` sets the QU bit on the PTR question.
    pub fn queries(&mut self, now: u64, unicast: bool) -> Result<Vec<Vec<u8>>, Error> {
        let q = |name: &Name, qtype, unicast| Question {
            name: name.clone(),
            qtype,
            class: IN,
            unicast,
        };
        let mut qs = vec![q(&self.service, PTR, unicast)];
        for inst in self.ptr_targets(now) {
            let srv = self.srv_targets(now, inst);
            if srv.is_empty() {
                qs.push(q(inst, SRV, false));
            }
            if self.cache.get(now, inst, TXT).is_empty() {
                qs.push(q(inst, TXT, false));
            }
            for (host, _) in srv {
                for t in [A, AAAA] {
                    if self.cache.get(now, host, t).is_empty() {
                        qs.push(q(host, t, false));
                    }
                }
            }
        }
        let mut out = Vec::new();
        for chunk in qs.chunks(QUESTIONS_PER_PACKET) {
            let known: Vec<Record> = chunk
                .iter()
                .flat_map(|q| self.cache.known_answers(now, q))
                .collect();
            out.extend(query_packets(chunk, &known, self.lim.max_packet)?);
        }
        self.next_at = now.saturating_add(self.interval);
        self.interval = (self.interval * 2).min(MAX_INTERVAL);
        Ok(out)
    }

    /// Drop expired entries; how many went.
    pub fn expire(&mut self, now: u64) -> usize {
        self.cache.expire(now)
    }
}
