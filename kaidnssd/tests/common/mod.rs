//! Builders for packets: with the crate's encoder, and raw bytes for the hostile ones.
#![allow(dead_code)]

use kaidnssd::msg::{AA, IN, Message, QR, RData, Record};
use kaidnssd::name::Name;

pub fn n(s: &str) -> Name {
    Name::parse(s).unwrap()
}

fn rec(owner: &str, ttl: u32, flush: bool, data: RData) -> Record {
    Record {
        name: n(owner),
        class: IN,
        cache_flush: flush,
        ttl,
        data,
    }
}

pub fn ptr(owner: &str, target: &str, ttl: u32) -> Record {
    rec(owner, ttl, false, RData::Ptr(n(target)))
}

pub fn srv(owner: &str, port: u16, target: &str, ttl: u32, flush: bool) -> Record {
    rec(
        owner,
        ttl,
        flush,
        RData::Srv {
            priority: 0,
            weight: 0,
            port,
            target: n(target),
        },
    )
}

pub fn txt(owner: &str, strings: &[&str], ttl: u32) -> Record {
    let s = strings.iter().map(|s| s.as_bytes().to_vec()).collect();
    rec(owner, ttl, true, RData::Txt(s))
}

pub fn a(owner: &str, ip: [u8; 4], ttl: u32) -> Record {
    rec(owner, ttl, true, RData::A(ip.into()))
}

pub fn aaaa(owner: &str, ip: [u8; 16], ttl: u32) -> Record {
    rec(owner, ttl, true, RData::Aaaa(ip.into()))
}

/// A response with these sections, encoded.
pub fn response(answers: Vec<Record>, additional: Vec<Record>) -> Vec<u8> {
    let m = Message {
        flags: QR | AA,
        answers,
        additional,
        ..Message::default()
    };
    m.encode(65535).unwrap()
}

pub const SVC: &str = "_ipp._tcp.local";
pub const INST: &str = "Office Printer._ipp._tcp.local";

/// What a printer sends: the PTR, then everything the browser needs.
pub fn printer_reply() -> Vec<u8> {
    response(
        vec![ptr(SVC, INST, 4500)],
        vec![
            srv(INST, 631, "printer.local", 120, true),
            txt(INST, &["txtvers=1", "rp=ipp/print", "Color", "note="], 4500),
            a("printer.local", [192, 168, 1, 20], 120),
            aaaa(
                "printer.local",
                [0xFE, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1],
                120,
            ),
        ],
    )
}

/// A header with these counts and flags.
pub fn header(flags: u16, qd: u16, an: u16, ns: u16, ar: u16) -> Vec<u8> {
    [0, 0, (flags >> 8) as u8, flags as u8]
        .into_iter()
        .chain([qd, an, ns, ar].into_iter().flat_map(u16::to_be_bytes))
        .collect()
}

/// Labels as a name in the wire format, with its zero.
pub fn raw_name(labels: &[&[u8]]) -> Vec<u8> {
    let mut v: Vec<u8> = labels
        .iter()
        .flat_map(|l| [&[l.len() as u8][..], l].concat())
        .collect();
    v.push(0);
    v
}

/// A record from raw parts: the owner as bytes, then type, class, TTL, RDATA.
pub fn raw_rr(owner: &[u8], rtype: u16, ttl: u32, rdata: &[u8]) -> Vec<u8> {
    let mut v = owner.to_vec();
    v.extend_from_slice(&rtype.to_be_bytes());
    v.extend_from_slice(&1u16.to_be_bytes());
    v.extend_from_slice(&ttl.to_be_bytes());
    v.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
    v.extend_from_slice(rdata);
    v
}

/// A response with one answer record, raw.
pub fn one_answer(rr: &[u8]) -> Vec<u8> {
    [header(0x8400, 0, 1, 0, 0), rr.to_vec()].concat()
}
