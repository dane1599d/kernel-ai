//! The writer: what it makes, byte for byte where that matters, and that
//! every file it makes reads back through kaical's own readers as it was.

mod common;

use common::Test;
use kaical::ical::End;
use kaical::rrule::{Freq, Rule};
use kaical::write::{self, FOLD, WriteError, Writer};
use kaical::{Address, Calendar, Contact, Event, Labeled, Limits, When, Window, vcard};
use tzcore::DateTime;

fn at(y: i32, m: u8, d: u8, h: u8, min: u8) -> DateTime {
    DateTime::date(y, m, d).at(h, min, 0)
}

fn stamp() -> DateTime {
    at(2024, 5, 1, 12, 0)
}

pub fn ev(uid: &str, start: When) -> Event {
    Event {
        line: 0,
        uid: uid.into(),
        summary: String::new(),
        description: String::new(),
        location: String::new(),
        start,
        end: End::None,
        rule: None,
        unsupported: None,
        rdates: Vec::new(),
        exdates: Vec::new(),
        recurrence_id: None,
    }
}

fn rule(freq: Freq) -> Rule {
    Rule {
        freq,
        interval: 1,
        count: None,
        until: None,
        by_month: Vec::new(),
        by_month_day: Vec::new(),
        by_day: Vec::new(),
        by_set_pos: Vec::new(),
        wkst: 1,
    }
}

/// `events` written and read back, with the lines they were read from
/// cleared so they compare to what was written.
fn round(events: &[Event]) -> (String, Calendar) {
    let text = write::ics(
        "-//kai//kaical//EN",
        Some("Mine"),
        events,
        &stamp(),
        &Limits::default(),
    )
    .unwrap();
    let mut cal = Calendar::parse(text.as_bytes(), &Limits::default()).unwrap();
    for e in &mut cal.events {
        e.line = 0;
    }
    assert_eq!(cal.events, events, "{text}");
    assert_eq!(cal.name.as_deref(), Some("Mine"));
    (text, cal)
}

fn round_cards(cards: &[Contact]) -> String {
    let text = write::vcf(cards, &Limits::default()).unwrap();
    let back = vcard::parse(text.as_bytes(), &Limits::default()).unwrap();
    assert_eq!(back, cards, "{text}");
    text
}

/// Every physical line: at most 75 octets, each UTF-8 on its own, each
/// ended by CRLF, and no bare CR or LF anywhere else.
fn check_lines(text: &str) {
    let body = text.strip_suffix("\r\n").expect("the file ends in CRLF");
    for line in body.split("\r\n") {
        assert!(line.len() <= FOLD, "{} octets", line.len());
        assert!(!line.contains(['\r', '\n']), "a bare CR or LF");
    }
}

#[test]
fn a_file_byte_for_byte() {
    let mut e = ev("1@kai", When::Utc(at(2024, 5, 2, 9, 30)));
    e.summary = "Lunch; with A, B \\ C\nthen back".into();
    e.end = End::Duration {
        days: 0,
        secs: 3600,
    };
    let (text, _) = round(&[e]);
    assert_eq!(
        text,
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//kai//kaical//EN\r\nX-WR-CALNAME:Mine\r\n\
         BEGIN:VEVENT\r\nUID:1@kai\r\nDTSTAMP:20240501T120000Z\r\nDTSTART:20240502T093000Z\r\n\
         DURATION:PT1H\r\nSUMMARY:Lunch\\; with A\\, B \\\\ C\\nthen back\r\nEND:VEVENT\r\n\
         END:VCALENDAR\r\n"
    );
}

#[test]
fn long_lines_fold_at_75_octets() {
    let mut e = ev("fold", When::Floating(at(2024, 1, 1, 9, 0)));
    e.description = "0123456789".repeat(40);
    let (text, _) = round(&[e]);
    check_lines(&text);
    let desc = text
        .lines()
        .position(|l| l.starts_with("DESCRIPTION"))
        .unwrap();
    let first = text.lines().nth(desc).unwrap();
    assert_eq!(first.len(), FOLD);
    assert!(text.lines().nth(desc + 1).unwrap().starts_with(' '));
    // A value that begins with a space keeps it across a fold.
    let mut e = ev("space", When::Floating(at(2024, 1, 1, 9, 0)));
    e.summary = format!("{} {}", "x".repeat(FOLD - "SUMMARY:".len() - 1), " lead");
    round(&[e]);
}

#[test]
fn a_four_byte_character_at_every_fold_point_stays_whole() {
    for pad in 0..8 {
        let mut e = ev("emoji", When::Floating(at(2024, 1, 1, 9, 0)));
        e.summary = format!("{}{}", "a".repeat(60 + pad), "😀é漢😀".repeat(20));
        let (text, _) = round(&[e]);
        check_lines(&text);
    }
}

#[test]
fn every_kind_of_time_and_end_round_trips() {
    let berlin = |wall| When::Zoned {
        tzid: "Europe/Berlin".into(),
        wall,
    };
    let mut events = vec![
        ev("date", When::Date(DateTime::date(2024, 2, 29))),
        ev("floating", When::Floating(at(2024, 3, 1, 8, 15))),
        ev("utc", When::Utc(at(1999, 12, 31, 23, 59))),
        ev("zoned", berlin(at(2024, 3, 31, 2, 30))),
    ];
    events[0].end = End::At(When::Date(DateTime::date(2024, 3, 2)));
    events[1].end = End::Duration {
        days: 2,
        secs: 3 * 3600 + 5 * 60 + 7,
    };
    events[2].end = End::Duration {
        days: -1,
        secs: -60,
    };
    events[3].end = End::At(berlin(at(2024, 3, 31, 4, 0)));
    let mut zero = ev("zero", When::Utc(at(2024, 1, 1, 0, 0)));
    zero.end = End::Duration { days: 0, secs: 0 };
    events.push(zero);
    round(&events);
}

#[test]
fn rules_and_their_dates_round_trip_and_expand_the_same() {
    let start = When::Zoned {
        tzid: "America/New_York".into(),
        wall: at(2024, 1, 5, 9, 0),
    };
    let mut monthly = ev("series", start.clone());
    let mut r = rule(Freq::Monthly);
    r.interval = 2;
    r.count = Some(10);
    r.by_day = vec![(Some(-1), 5), (Some(2), 1), (None, 3)];
    r.by_set_pos = vec![1, -1];
    r.wkst = 0;
    monthly.rule = Some(r);
    monthly.end = End::Duration {
        days: 0,
        secs: 1800,
    };
    monthly.exdates = vec![When::Zoned {
        tzid: "America/New_York".into(),
        wall: at(2024, 3, 29, 9, 0),
    }];
    monthly.rdates = vec![When::Utc(at(2024, 2, 14, 18, 0))];
    let mut yearly = ev("bday", When::Date(DateTime::date(2020, 2, 29)));
    let mut r = rule(Freq::Yearly);
    r.by_month = vec![2, 3];
    r.by_month_day = vec![29, -1];
    r.until = Some(When::Date(DateTime::date(2030, 1, 1)));
    yearly.rule = Some(r);
    let mut weekly = ev("standup", When::Utc(at(2024, 1, 1, 15, 0)));
    let mut r = rule(Freq::Weekly);
    r.until = Some(When::Utc(at(2024, 6, 1, 0, 0)));
    r.by_day = vec![(None, 1), (None, 3), (None, 5)];
    weekly.rule = Some(r);
    let mut moved = ev(
        "series",
        When::Zoned {
            tzid: "America/New_York".into(),
            wall: at(2024, 3, 9, 10, 0),
        },
    );
    moved.recurrence_id = Some(When::Zoned {
        tzid: "America/New_York".into(),
        wall: at(2024, 3, 8, 9, 0),
    });
    let events = [monthly, yearly, weekly, moved];
    let (text, back) = round(&events);
    // Parts at their defaults (INTERVAL=1, WKST=MO) are left out.
    let text = text.replace("\r\n ", "");
    assert!(
        text.contains("\r\nRRULE:FREQ=WEEKLY;UNTIL=20240601T000000Z;BYDAY=MO,WE,FR\r\n"),
        "{text}"
    );
    assert!(
        text.contains(";WKST=SU\r\n") && text.contains("FREQ=MONTHLY;INTERVAL=2;COUNT=10;"),
        "{text}"
    );
    let zones = Test::new();
    let window = Window {
        from: 1_700_000_000,
        to: 1_900_000_000,
    };
    let original = Calendar {
        name: Some("Mine".into()),
        events: events.to_vec(),
    };
    let limits = Limits::default();
    assert_eq!(
        original.expand(window, &zones, &limits).unwrap(),
        back.expand(window, &zones, &limits).unwrap()
    );
}

#[test]
fn files_the_reader_takes_are_written_back_the_same() {
    let files = [
        common::ics(&common::event(
            ";TZID=US/Old:19970902T090000",
            "RRULE:FREQ=MONTHLY;BYDAY=FR;BYMONTHDAY=13\r\n",
        )),
        common::ics(&common::event(
            ";VALUE=DATE:20240101",
            "SUMMARY:New\\, year\\; \\\\ \\N\r\nLOCATION:Home\r\nEXDATE;VALUE=DATE:20250101,20260101\r\n\
             RRULE:FREQ=YEARLY;UNTIL=20300101\r\n",
        )),
    ];
    for file in files {
        let first = common::parse(&file);
        let text = write::ics(
            "-//kai//kaical//EN",
            None,
            &first.events,
            &stamp(),
            &Limits::default(),
        )
        .unwrap();
        let second = Calendar::parse(text.as_bytes(), &Limits::default()).unwrap();
        let strip = |c: &Calendar| -> Vec<Event> {
            c.events
                .iter()
                .cloned()
                .map(|mut e| {
                    e.line = 0;
                    e
                })
                .collect()
        };
        assert_eq!(strip(&first), strip(&second), "{text}");
    }
}

fn contact(version: u8) -> Contact {
    Contact {
        version,
        uid: "urn:uuid:4fbe8971-0bc3-424c-9c26-36c3e1eff6b1".into(),
        name: "Dr. Ana María O'Neil, Jr.".into(),
        family: "O'Neil".into(),
        given: "Ana María".into(),
        additional: "B; C".into(),
        prefix: "Dr.".into(),
        suffix: "Jr., PhD".into(),
        org: vec!["Kai, Inc.".into(), "R&D; Labs".into()],
        title: "Chief \\ Tinkerer".into(),
        emails: vec![
            Labeled {
                kind: vec!["work".into(), "pref".into()],
                value: "ana@kai.example".into(),
            },
            Labeled {
                kind: vec![],
                value: "ana@home.example".into(),
            },
        ],
        phones: vec![Labeled {
            kind: vec!["cell".into()],
            value: "+1 555 0100".into(),
        }],
        urls: vec![Labeled {
            kind: vec!["work".into()],
            value: "https://kai.example/~ana?x=1;y=2".into(),
        }],
        addresses: vec![Address {
            kind: vec!["home".into()],
            po_box: String::new(),
            extended: "Apt 4".into(),
            street: "1 Main St, Rear".into(),
            locality: "Springfield".into(),
            region: "IL".into(),
            postal_code: "62701".into(),
            country: "USA".into(),
        }],
        birthday: Some("1985-04-12".into()),
        note: "Met at the conference.\nLikes: tea, chess; jazz".into(),
    }
}

#[test]
fn cards_of_both_versions_round_trip() {
    let text = round_cards(&[contact(3), contact(4)]);
    check_lines(&text);
    assert!(text.contains("VERSION:3.0\r\n") && text.contains("VERSION:4.0\r\n"));
    assert!(
        text.contains("EMAIL;TYPE=work,pref:ana@kai.example\r\n"),
        "{text}"
    );
    // An empty FN is written as the reader would make it from N.
    let mut bare = Contact {
        version: 4,
        given: "Ana".into(),
        family: "Ng".into(),
        ..Contact::default()
    };
    let text = write::vcf(std::slice::from_ref(&bare), &Limits::default()).unwrap();
    assert!(text.contains("FN:Ana Ng\r\n"));
    bare.name = "Ana Ng".into();
    round_cards(&[bare]);
}

#[test]
fn parameters_are_quoted_when_they_must_be() {
    let mut w = Writer::new(Limits::default());
    w.begin("VCALENDAR").unwrap();
    w.text("X-A", &[("X-P", &["a:b", "c;d", "e,f", "plain", ""])], "v")
        .unwrap();
    w.end().unwrap();
    let text = w.finish().unwrap();
    assert!(
        text.contains("X-A;X-P=\"a:b\",\"c;d\",\"e,f\",plain,:v\r\n"),
        "{text}"
    );
    let props = kaical::lines::read(&text, &Limits::default()).unwrap();
    let values: Vec<&str> = props[1].params.iter().map(|(_, v)| v.as_str()).collect();
    assert_eq!(values, ["a:b", "c;d", "e,f", "plain", ""]);
}

#[test]
fn what_can_not_be_written_is_named() {
    let ok = ev("x", When::Utc(at(2024, 1, 1, 0, 0)));
    let write = |e: Event| write::ics("p", None, &[e], &stamp(), &Limits::default()).unwrap_err();
    let mut e = ok.clone();
    e.uid.clear();
    assert_eq!(
        write(e),
        WriteError::Bad {
            name: "UID".into(),
            why: "an event with no UID"
        }
    );
    let mut e = ok.clone();
    e.start = When::Utc(at(10_000, 1, 1, 0, 0));
    assert!(matches!(write(e), WriteError::Bad { .. }));
    let mut e = ok.clone();
    e.start = When::Utc(DateTime {
        year: 2023,
        month: 2,
        day: 29,
        hour: 0,
        minute: 0,
        second: 0,
    });
    assert!(matches!(write(e), WriteError::Bad { .. }));
    let mut e = ok.clone();
    e.end = End::Duration { days: 1, secs: -1 };
    assert!(matches!(write(e), WriteError::Bad { .. }));
    let rules: [fn(&mut Rule); 7] = [
        |r| r.interval = 0,
        |r| r.count = Some(0),
        |r| r.by_month = vec![13],
        |r| r.by_month_day = vec![0],
        |r| r.by_day = vec![(Some(54), 1)],
        |r| r.by_set_pos = vec![367],
        |r| r.until = Some(When::Floating(at(2025, 1, 1, 0, 0))),
    ];
    for bend in rules {
        let mut e = ok.clone();
        let mut r = rule(Freq::Daily);
        bend(&mut r);
        e.rule = Some(r);
        assert!(matches!(write(e), WriteError::Bad { .. }));
    }
    let card = Contact {
        version: 2,
        name: "x".into(),
        ..Contact::default()
    };
    assert!(matches!(
        write::vcf(&[card], &Limits::default()),
        Err(WriteError::Bad { .. })
    ));
}

#[test]
fn blocks_must_pair() {
    let mut w = Writer::new(Limits::default());
    assert_eq!(w.text("SUMMARY", &[], "x"), Err(WriteError::Unbalanced));
    assert_eq!(w.end(), Err(WriteError::Unbalanced));
    w.begin("VCALENDAR").unwrap();
    assert_eq!(w.finish(), Err(WriteError::Unbalanced));
}
