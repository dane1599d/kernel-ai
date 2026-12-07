//! Shared by the tests: the base URL, a multistatus wrapper, an event stream
//! of an XML text (so a generated request is compared with an RFC example by
//! what it says, not by its spaces), and a small PRNG.
#![allow(dead_code)]

use kaidav::{Base, Error, Limits, Multistatus, Request, parse_multistatus};
use kaidoc::xml::{Event, Ns, Reader};

pub fn base() -> Base {
    Base::parse("https://cal.example.com/dav/").unwrap()
}

pub fn lim() -> Limits {
    Limits::default()
}

pub fn ms(body: &str) -> Result<Multistatus, Error> {
    parse_multistatus(207, body.as_bytes(), &base(), &lim())
}

pub fn ms_with(b: &Base, l: &Limits, body: &str) -> Result<Multistatus, Error> {
    parse_multistatus(207, body.as_bytes(), b, l)
}

/// The elements, attributes and text of `xml`, one line each, no space-only
/// text, namespaces resolved.
pub fn events(xml: &str) -> Vec<String> {
    let mut r = Reader::new(xml.as_bytes(), kaidoc::Limits::default()).expect("well-formed XML");
    let mut out = Vec::new();
    while let Some(e) = r.event().expect("well-formed XML") {
        match e {
            Event::Start(t) => {
                let mut attrs: Vec<String> = t
                    .attrs
                    .iter()
                    .map(|a| format!("{}={}", a.local, a.value))
                    .collect();
                attrs.sort();
                out.push(format!("<{} {:?} {}", t.local, ns(t.ns), attrs.join(",")));
            }
            Event::End(_, l) => out.push(format!(">{l}")),
            Event::Text(t) if !t.trim().is_empty() => out.push(format!("'{}'", t.trim())),
            Event::Text(_) => {}
        }
    }
    out
}

fn ns(n: Ns) -> &'static str {
    match n {
        Ns::Dav => "DAV",
        Ns::CalDav => "CALDAV",
        Ns::CardDav => "CARDDAV",
        Ns::CalServer => "CS",
        _ => "other",
    }
}

pub fn body(r: &Request) -> &str {
    std::str::from_utf8(&r.body).unwrap()
}

pub fn header<'a>(r: &'a Request, name: &str) -> Option<&'a str> {
    r.headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// xorshift64.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

pub const ICS_A: &str = "BEGIN:VCALENDAR\nVERSION:2.0\nPRODID:-//Example//EN\nBEGIN:VEVENT\nUID:abcd1@example.com\nDTSTAMP:20060102T000000Z\nDTSTART:20060104T100000Z\nDTEND:20060104T110000Z\nSUMMARY:Planning\nEND:VEVENT\nEND:VCALENDAR\n";
pub const VCF_A: &str = "BEGIN:VCARD\nVERSION:3.0\nUID:card-1\nFN:Cyrus Daboo\nN:Daboo;Cyrus;;;\nEMAIL;TYPE=work:cyrus@example.com\nEND:VCARD\n";

/// One `response` of etags, for the sync and work tests.
pub fn member(path: &str, etag: &str) -> String {
    format!(
        "<D:response><D:href>{path}</D:href><D:propstat><D:prop><D:getetag>\"{etag}\"</D:getetag></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"
    )
}

pub fn wrap(inner: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><D:multistatus xmlns:D=\"DAV:\" xmlns:C=\"urn:ietf:params:xml:ns:caldav\" xmlns:A=\"urn:ietf:params:xml:ns:carddav\" xmlns:CS=\"http://calendarserver.org/ns/\">{inner}</D:multistatus>"
    )
}
