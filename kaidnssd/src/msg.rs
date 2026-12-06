//! DNS messages: the types, and reading them.

use crate::name::{Name, read_name};
use crate::{Error, Limits};
use alloc::vec::Vec;
use core::net::{Ipv4Addr, Ipv6Addr};

pub const A: u16 = 1;
pub const PTR: u16 = 12;
pub const TXT: u16 = 16;
pub const AAAA: u16 = 28;
pub const SRV: u16 = 33;
pub const ANY: u16 = 255;
/// The Internet class.
pub const IN: u16 = 1;

/// The QR bit: this is a response.
pub const QR: u16 = 0x8000;
/// The AA bit, which mDNS responses set.
pub const AA: u16 = 0x0400;
/// The TC bit: more known answers follow in the next packet.
pub const TC: u16 = 0x0200;

/// A question. `unicast` is the top bit of the class (QU in mDNS).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub name: Name,
    pub qtype: u16,
    pub class: u16,
    pub unicast: bool,
}

/// What a record holds. Types this crate does not read are `Other`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RData {
    A(Ipv4Addr),
    Aaaa(Ipv6Addr),
    Ptr(Name),
    Srv {
        priority: u16,
        weight: u16,
        port: u16,
        target: Name,
    },
    Txt(Vec<Vec<u8>>),
    Other {
        rtype: u16,
    },
}

impl RData {
    pub fn rtype(&self) -> u16 {
        match self {
            RData::A(_) => A,
            RData::Aaaa(_) => AAAA,
            RData::Ptr(_) => PTR,
            RData::Srv { .. } => SRV,
            RData::Txt(_) => TXT,
            RData::Other { rtype } => *rtype,
        }
    }

    /// Equal, with names compared ignoring ASCII case.
    pub fn same(&self, o: &RData) -> bool {
        match (self, o) {
            (RData::Ptr(a), RData::Ptr(b)) => a.same(b),
            (
                RData::Srv {
                    priority: p,
                    weight: w,
                    port: q,
                    target: a,
                },
                RData::Srv {
                    priority: p2,
                    weight: w2,
                    port: q2,
                    target: b,
                },
            ) => (p, w, q) == (p2, w2, q2) && a.same(b),
            _ => self == o,
        }
    }
}

/// A resource record. `cache_flush` is the top bit of the class.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub name: Name,
    pub class: u16,
    pub cache_flush: bool,
    pub ttl: u32,
    pub data: RData,
}

/// A message: the header's id and flags, and the four sections.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Message {
    pub id: u16,
    pub flags: u16,
    pub questions: Vec<Question>,
    pub answers: Vec<Record>,
    pub authority: Vec<Record>,
    pub additional: Vec<Record>,
}

impl Message {
    pub fn is_response(&self) -> bool {
        self.flags & QR != 0
    }

    pub fn opcode(&self) -> u8 {
        (self.flags >> 11 & 0xF) as u8
    }

    pub fn rcode(&self) -> u8 {
        (self.flags & 0xF) as u8
    }

    /// Read a message. Nothing is allocated for a count before it is checked
    /// against the bytes left (a question is at least 5 bytes, a record 11).
    pub fn parse(pkt: &[u8], lim: &Limits) -> Result<Message, Error> {
        Message::parse_counted(pkt, lim, &mut 0)
    }

    /// As [`Message::parse`], adding the steps taken to `work`.
    pub fn parse_counted(pkt: &[u8], lim: &Limits, work: &mut u64) -> Result<Message, Error> {
        if pkt.len() < 12 {
            return Err(Error::Truncated);
        }
        let w = |i: usize| usize::from(u16::from_be_bytes([pkt[i], pkt[i + 1]]));
        let counts = [w(4), w(6), w(8), w(10)];
        if counts.iter().sum::<usize>() > lim.max_records {
            return Err(Error::TooMany);
        }
        let need = counts[0] * 5 + (counts[1] + counts[2] + counts[3]) * 11;
        if need > pkt.len() - 12 {
            return Err(Error::CountMismatch);
        }
        let mut m = Message {
            id: w(0) as u16,
            flags: w(2) as u16,
            ..Message::default()
        };
        // The counts were checked against the bytes left, so these are small.
        m.questions.reserve_exact(counts[0]);
        let mut pos = 12;
        for _ in 0..counts[0] {
            let (name, p) = read_name(pkt, pos, lim.max_jumps, work)?;
            let f = pkt.get(p..p + 4).ok_or(Error::Truncated)?;
            let c = u16::from_be_bytes([f[2], f[3]]);
            m.questions.push(Question {
                name,
                qtype: u16::from_be_bytes([f[0], f[1]]),
                class: c & 0x7FFF,
                unicast: c & 0x8000 != 0,
            });
            pos = p + 4;
        }
        for (i, n) in counts[1..].iter().enumerate() {
            let sec = match i {
                0 => &mut m.answers,
                1 => &mut m.authority,
                _ => &mut m.additional,
            };
            sec.reserve_exact(*n);
            for _ in 0..*n {
                let (r, p) = read_record(pkt, pos, lim, work)?;
                sec.push(r);
                pos = p;
            }
        }
        if pos != pkt.len() {
            return Err(Error::Trailing);
        }
        Ok(m)
    }
}

fn read_record(
    pkt: &[u8],
    pos: usize,
    lim: &Limits,
    work: &mut u64,
) -> Result<(Record, usize), Error> {
    let (name, p) = read_name(pkt, pos, lim.max_jumps, work)?;
    *work += 1;
    let f = pkt.get(p..p + 10).ok_or(Error::Truncated)?;
    let rtype = u16::from_be_bytes([f[0], f[1]]);
    let c = u16::from_be_bytes([f[2], f[3]]);
    let ttl = u32::from_be_bytes([f[4], f[5], f[6], f[7]]);
    let (start, len) = (p + 10, usize::from(u16::from_be_bytes([f[8], f[9]])));
    let end = start + len;
    if end > pkt.len() {
        return Err(Error::RdataPastEnd);
    }
    let data = read_rdata(pkt, rtype, start, end, lim, work)?;
    let rec = Record {
        name,
        class: c & 0x7FFF,
        cache_flush: c & 0x8000 != 0,
        // RFC 2181 8: a TTL with the top bit set counts as zero.
        ttl: if ttl > 0x7FFF_FFFF { 0 } else { ttl },
        data,
    };
    Ok((rec, end))
}

fn read_rdata(
    pkt: &[u8],
    rtype: u16,
    start: usize,
    end: usize,
    lim: &Limits,
    work: &mut u64,
) -> Result<RData, Error> {
    let b = &pkt[start..end];
    // A name inside RDATA must end exactly where the RDATA does.
    let name_at = |at: usize, work: &mut u64| -> Result<Name, Error> {
        let (n, e) = read_name(pkt, at, lim.max_jumps, work)?;
        if e != end {
            return Err(Error::BadRdata);
        }
        Ok(n)
    };
    Ok(match rtype {
        A => RData::A(<[u8; 4]>::try_from(b).map_err(|_| Error::BadRdata)?.into()),
        AAAA => RData::Aaaa(<[u8; 16]>::try_from(b).map_err(|_| Error::BadRdata)?.into()),
        PTR => RData::Ptr(name_at(start, work)?),
        SRV => {
            if b.len() < 7 {
                return Err(Error::BadRdata);
            }
            let w = |i: usize| u16::from_be_bytes([b[i], b[i + 1]]);
            RData::Srv {
                priority: w(0),
                weight: w(2),
                port: w(4),
                target: name_at(start + 6, work)?,
            }
        }
        TXT => {
            let (mut strings, mut at) = (Vec::new(), 0);
            while at < b.len() {
                *work += 1;
                let n = usize::from(b[at]);
                let s = b.get(at + 1..at + 1 + n).ok_or(Error::TxtOverrun)?;
                if strings.len() >= lim.max_txt_strings {
                    return Err(Error::TooMany);
                }
                strings.push(s.to_vec());
                at += 1 + n;
            }
            // RFC 6763 6.1: no RDATA and one empty string are the same.
            if strings.len() == 1 && strings[0].is_empty() {
                strings.clear();
            }
            RData::Txt(strings)
        }
        _ => RData::Other { rtype },
    })
}
