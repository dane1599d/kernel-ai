//! Writing messages, with name compression.

use crate::Error;
use crate::msg::{Message, Question, RData, Record, TC};
use crate::name::Name;
use alloc::vec;
use alloc::vec::Vec;

/// A packet being written. Every name it has written is remembered by the offset
/// of each suffix, so a later name can point at one.
struct Writer {
    buf: Vec<u8>,
    seen: Vec<(u16, Vec<u8>)>,
    max: usize,
}

impl Writer {
    fn new(max: usize) -> Writer {
        Writer {
            buf: vec![0; 12],
            seen: Vec::new(),
            max,
        }
    }

    fn mark(&self) -> (usize, usize) {
        (self.buf.len(), self.seen.len())
    }

    fn rollback(&mut self, m: (usize, usize)) {
        self.buf.truncate(m.0);
        self.seen.truncate(m.1);
    }

    fn fit(&self) -> Result<(), Error> {
        if self.buf.len() > self.max {
            return Err(Error::PacketTooBig);
        }
        Ok(())
    }

    fn name(&mut self, n: &Name, compress: bool) {
        for suffix in n.suffixes() {
            let hit = self
                .seen
                .iter()
                .find(|(_, s)| s.eq_ignore_ascii_case(suffix));
            if let (true, Some((off, _))) = (compress, hit) {
                self.buf.extend_from_slice(&(0xC000 | off).to_be_bytes());
                return;
            }
            if self.buf.len() < 0x4000 {
                self.seen.push((self.buf.len() as u16, suffix.to_vec()));
            }
            let first = usize::from(suffix[0]) + 1;
            self.buf.extend_from_slice(&suffix[..first]);
        }
        self.buf.push(0);
    }

    fn question(&mut self, q: &Question) -> Result<(), Error> {
        let m = self.mark();
        self.name(&q.name, true);
        self.buf.extend_from_slice(&q.qtype.to_be_bytes());
        let c = q.class & 0x7FFF | if q.unicast { 0x8000 } else { 0 };
        self.buf.extend_from_slice(&c.to_be_bytes());
        self.fit().inspect_err(|_| self.rollback(m))
    }

    fn record(&mut self, r: &Record) -> Result<(), Error> {
        let m = self.mark();
        let res = self.record_inner(r);
        if res.is_err() {
            self.rollback(m);
        }
        res
    }

    fn record_inner(&mut self, r: &Record) -> Result<(), Error> {
        self.name(&r.name, true);
        self.buf.extend_from_slice(&r.data.rtype().to_be_bytes());
        let c = r.class & 0x7FFF | if r.cache_flush { 0x8000 } else { 0 };
        self.buf.extend_from_slice(&c.to_be_bytes());
        self.buf.extend_from_slice(&r.ttl.to_be_bytes());
        let len_at = self.buf.len();
        self.buf.extend_from_slice(&[0, 0]);
        match &r.data {
            RData::A(a) => self.buf.extend_from_slice(&a.octets()),
            RData::Aaaa(a) => self.buf.extend_from_slice(&a.octets()),
            RData::Ptr(n) => self.name(n, true),
            RData::Srv {
                priority,
                weight,
                port,
                target,
            } => {
                for v in [priority, weight, port] {
                    self.buf.extend_from_slice(&v.to_be_bytes());
                }
                // RFC 2782: the target is not compressed.
                self.name(target, false);
            }
            RData::Txt(strings) => {
                if strings.is_empty() {
                    self.buf.push(0); // RFC 6763 6.1: an empty TXT is one empty string
                }
                for s in strings {
                    self.buf
                        .push(u8::try_from(s.len()).map_err(|_| Error::BadRdata)?);
                    self.buf.extend_from_slice(s);
                }
            }
            RData::Other { .. } => return Err(Error::BadRdata),
        }
        let n = u16::try_from(self.buf.len() - len_at - 2).map_err(|_| Error::BadRdata)?;
        self.buf[len_at..len_at + 2].copy_from_slice(&n.to_be_bytes());
        self.fit()
    }

    fn finish(mut self, id: u16, flags: u16, counts: [usize; 4]) -> Vec<u8> {
        self.buf[0..2].copy_from_slice(&id.to_be_bytes());
        self.buf[2..4].copy_from_slice(&flags.to_be_bytes());
        for (i, c) in counts.iter().enumerate() {
            self.buf[4 + 2 * i..6 + 2 * i].copy_from_slice(&(*c as u16).to_be_bytes());
        }
        self.buf
    }
}

impl Message {
    /// Write the message, compressing names, in at most `max` bytes. At most 65535
    /// records in a section are counted.
    pub fn encode(&self, max: usize) -> Result<Vec<u8>, Error> {
        let mut w = Writer::new(max);
        for q in &self.questions {
            w.question(q)?;
        }
        for r in self
            .answers
            .iter()
            .chain(&self.authority)
            .chain(&self.additional)
        {
            w.record(r)?;
        }
        let c = [
            self.questions.len(),
            self.answers.len(),
            self.authority.len(),
            self.additional.len(),
        ];
        if c.iter().any(|n| *n > 0xFFFF) {
            return Err(Error::TooMany);
        }
        Ok(w.finish(self.id, self.flags, c))
    }
}

/// The packets of an mDNS query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Queries {
    pub packets: Vec<Vec<u8>>,
    /// Questions left out because they do not fit a packet of the size asked,
    /// even alone.
    pub skipped: usize,
}

/// Whether a known answer `r` is one for `q`.
fn answers(q: &Question, r: &Record) -> bool {
    r.class == q.class
        && r.name.same(&q.name)
        && (q.qtype == crate::msg::ANY || q.qtype == r.data.rtype())
}

/// mDNS queries for `questions`, with `known` answers for the responders to leave
/// out (RFC 6762 7.1), in packets of at most `max` bytes. Questions go into a
/// packet while they fit and the rest into the next; each packet lists the known
/// answers for its own questions, and if they do not all fit the rest follow in
/// more packets, each but the last with the TC bit set (7.2). A question or a
/// known answer that cannot fit alone is left out.
pub fn query_packets(questions: &[Question], known: &[Record], max: usize) -> Queries {
    let mut out = Queries {
        packets: Vec::new(),
        skipped: 0,
    };
    let fits_alone = |r: &Record| Writer::new(max).record(r).is_ok();
    let mut i = 0;
    while i < questions.len() {
        let (start, mut w) = (i, Writer::new(max));
        while i < questions.len() && w.question(&questions[i]).is_ok() {
            i += 1;
        }
        if i == start {
            out.skipped += 1;
            i += 1;
            continue;
        }
        let group = &questions[start..i];
        let (mut qd, mut an) = (group.len(), 0);
        let mine = known
            .iter()
            .filter(|r| group.iter().any(|q| answers(q, r)) && fits_alone(r));
        for r in mine {
            if w.record(r).is_ok() {
                an += 1;
                continue;
            }
            out.packets
                .push(core::mem::replace(&mut w, Writer::new(max)).finish(0, TC, [qd, an, 0, 0]));
            qd = 0;
            an = usize::from(w.record(r).is_ok());
        }
        out.packets.push(w.finish(0, 0, [qd, an, 0, 0]));
    }
    out
}
