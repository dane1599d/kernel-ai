#![allow(dead_code)]

use kaical::{Calendar, Expansion, Instance, Limits, Window, Zones};
use tzcore::{DateTime, Zone};

/// The zones the tests name, each from its POSIX rule: `US/Old` is the US's
/// 1987-2006 rule (RFC 5545's examples are of 1997), `America/New_York` the
/// rule since 2007, and `Europe/Berlin` the EU's.
pub struct Test {
    old: Zone,
    new: Zone,
    berlin: Zone,
    pub local: Option<Zone>,
}

impl Test {
    pub fn new() -> Self {
        Self {
            old: Zone::from_rule("EST5EDT,M4.1.0,M10.5.0").unwrap(),
            new: Zone::from_rule("EST5EDT,M3.2.0,M11.1.0").unwrap(),
            berlin: Zone::from_rule("CET-1CEST,M3.5.0,M10.5.0/3").unwrap(),
            local: None,
        }
    }
}

impl Zones for Test {
    fn zone(&self, tzid: &str) -> Option<&Zone> {
        match tzid {
            "US/Old" => Some(&self.old),
            "America/New_York" => Some(&self.new),
            "Europe/Berlin" => Some(&self.berlin),
            _ => None,
        }
    }

    fn local(&self) -> Option<&Zone> {
        self.local.as_ref()
    }
}

pub fn utc(y: i32, m: u8, d: u8, h: u8, min: u8) -> i64 {
    DateTime::date(y, m, d).at(h, min, 0).seconds()
}

pub fn ics(events: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//kaical//test//EN\r\n{events}END:VCALENDAR\r\n"
    )
}

/// One event: `start` is what follows `DTSTART` (`;TZID=US/Old:19970902T090000`).
pub fn event(start: &str, extra: &str) -> String {
    format!("BEGIN:VEVENT\r\nUID:u1\r\nDTSTART{start}\r\n{extra}END:VEVENT\r\n")
}

pub fn parse(text: &str) -> Calendar {
    Calendar::parse(text.as_bytes(), &Limits::default()).expect("parses")
}

/// 1990 to 2100.
pub const ALL: Window = Window {
    from: 631_152_000,
    to: 4_102_444_800,
};

pub fn expand(cal: &Calendar, zones: &Test, window: Window) -> Expansion {
    cal.expand(window, zones, &Limits::default())
        .expect("expands")
}

/// `YYYY-MM-DD` of each instance's start on `zone`'s wall clock.
pub fn dates(found: &[Instance], zone: &Zone) -> Vec<String> {
    found
        .iter()
        .map(|n| {
            let (w, _) = zone.local(n.start);
            format!("{:04}-{:02}-{:02}", w.year, w.month, w.day)
        })
        .collect()
}
