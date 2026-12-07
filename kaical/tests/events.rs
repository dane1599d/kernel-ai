//! Events: RFC 5545 3.6.1's example, text, durations, windows, and the
//! exceptions to a series.

mod common;

use common::*;
use kaical::{Calendar, Error, Limits, Window};

const RFC_EXAMPLE: &str = "BEGIN:VCALENDAR\r
VERSION:2.0\r
PRODID:-//hacksw/handcal//NONSGML v1.0//EN\r
BEGIN:VEVENT\r
UID:19970610T172345Z-AF23B2@example.com\r
DTSTAMP:19970610T172345Z\r
DTSTART:19970714T170000Z\r
DTEND:19970715T040000Z\r
SUMMARY:Bastille Day Party\r
END:VEVENT\r
END:VCALENDAR\r
";

#[test]
fn the_rfcs_own_event() {
    let cal = Calendar::parse(RFC_EXAMPLE.as_bytes(), &Limits::default()).unwrap();
    assert_eq!(cal.events.len(), 1);
    let e = &cal.events[0];
    assert_eq!(e.uid, "19970610T172345Z-AF23B2@example.com");
    assert_eq!(e.summary, "Bastille Day Party");
    let zones = Test::new();
    let found = expand(&cal, &zones, ALL).instances;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].start, utc(1997, 7, 14, 17, 0));
    assert_eq!(found[0].end, utc(1997, 7, 15, 4, 0));
    assert!(!found[0].all_day);
}

#[test]
fn folded_lines_and_escapes_read_as_text() {
    // RFC 5545 3.1's folding example, and the escapes of 3.3.11.
    let text = ics("BEGIN:VEVENT\r\nUID:a\r\nDTSTART:20240101T000000Z\r\n\
         DESCRIPTION:This is a lo\r\n ng description\r\n  that exists on a long line.\r\n\
         SUMMARY:Lunch\\, with a \\; colon\\nand a \\\\ slash\r\n\
         LOCATION:Caf\u{e9} \u{2615}\r\nEND:VEVENT\r\n");
    let e = &parse(&text).events[0];
    assert_eq!(
        e.description,
        "This is a long description that exists on a long line."
    );
    assert_eq!(e.summary, "Lunch, with a ; colon\nand a \\ slash");
    assert_eq!(e.location, "Caf\u{e9} \u{2615}");
}

#[test]
fn a_bare_lf_and_a_byte_order_mark_are_read() {
    let text = format!(
        "\u{feff}{}",
        ics(&event(":20240101T000000Z", "")).replace("\r\n", "\n")
    );
    assert_eq!(parse(&text).events.len(), 1);
}

#[test]
fn an_all_day_event_and_its_end_date() {
    let zones = Test::new();
    let cal = parse(&ics(&event(
        ";VALUE=DATE:20240301",
        "DTEND;VALUE=DATE:20240304\r\n",
    )));
    let found = expand(&cal, &zones, ALL).instances;
    assert_eq!(found.len(), 1);
    assert!(found[0].all_day);
    assert_eq!(found[0].end - found[0].start, 3 * 86_400);
    // With no end it is a day.
    let one = parse(&ics(&event(";VALUE=DATE:20240301", "")));
    let found = expand(&one, &zones, ALL).instances;
    assert_eq!(found[0].end - found[0].start, 86_400);
}

#[test]
fn a_duration_and_the_zone_it_starts_in() {
    let zones = Test::new();
    let cal = parse(&ics(&event(
        ";TZID=America/New_York:20240615T090000",
        "DURATION:PT1H30M\r\n",
    )));
    let n = expand(&cal, &zones, ALL).instances[0];
    assert_eq!(n.start, utc(2024, 6, 15, 13, 0));
    assert_eq!(n.end, utc(2024, 6, 15, 14, 30));
    // Whole days hold the wall clock across a change: a day from 09:00 on
    // 2024-11-02 is 09:00 on the 3rd, 25 hours later.
    let long = parse(&ics(&event(
        ";TZID=America/New_York:20241102T090000",
        "DURATION:P1D\r\n",
    )));
    let n = expand(&long, &zones, ALL).instances[0];
    assert_eq!(n.end - n.start, 25 * 3600);
}

#[test]
fn a_floating_time_is_read_in_the_persons_zone() {
    let mut zones = Test::new();
    let cal = parse(&ics(&event(":20240615T090000", "")));
    assert_eq!(
        expand(&cal, &zones, ALL).instances[0].start,
        utc(2024, 6, 15, 9, 0)
    );
    zones.local = Some(tzcore::Zone::from_rule("CET-1CEST,M3.5.0,M10.5.0/3").unwrap());
    assert_eq!(
        expand(&cal, &zones, ALL).instances[0].start,
        utc(2024, 6, 15, 7, 0)
    );
}

#[test]
fn the_window_chooses_the_instances() {
    let zones = Test::new();
    let cal = parse(&ics(&event(
        ":20240101T100000Z",
        "RRULE:FREQ=DAILY\r\nDURATION:PT2H\r\n",
    )));
    let window = Window {
        from: utc(2024, 1, 10, 0, 0),
        to: utc(2024, 1, 13, 0, 0),
    };
    let found = expand(&cal, &zones, window).instances;
    let starts: Vec<i64> = found.iter().map(|n| n.start).collect();
    assert_eq!(
        starts,
        [
            utc(2024, 1, 10, 10, 0),
            utc(2024, 1, 11, 10, 0),
            utc(2024, 1, 12, 10, 0)
        ]
    );
    // One that began before the window and ends in it counts.
    let window = Window {
        from: utc(2024, 1, 10, 11, 0),
        to: utc(2024, 1, 10, 11, 30),
    };
    assert_eq!(expand(&cal, &zones, window).instances.len(), 1);
    // An empty or backwards window is empty.
    let none = Window { from: 5, to: 5 };
    assert!(expand(&cal, &zones, none).instances.is_empty());
}

#[test]
fn exdate_rdate_and_a_changed_instance() {
    let zones = Test::new();
    let master = event(
        ":20240101T100000Z",
        "RRULE:FREQ=DAILY;COUNT=4\r\nEXDATE:20240102T100000Z\r\nRDATE:20240110T100000Z\r\n",
    );
    let moved = "BEGIN:VEVENT\r\nUID:u1\r\nRECURRENCE-ID:20240103T100000Z\r\n\
                 DTSTART:20240103T150000Z\r\nSUMMARY:moved\r\nEND:VEVENT\r\n";
    let cal = parse(&ics(&format!("{master}{moved}")));
    let found = expand(&cal, &zones, ALL).instances;
    let starts: Vec<i64> = found.iter().map(|n| n.start).collect();
    assert_eq!(
        starts,
        [
            utc(2024, 1, 1, 10, 0),
            // the 2nd excluded; the 3rd stands in at 15:00
            utc(2024, 1, 3, 15, 0),
            utc(2024, 1, 4, 10, 0),
            utc(2024, 1, 10, 10, 0),
        ]
    );
    assert_eq!(cal.events[found[1].event].summary, "moved");
}

#[test]
fn a_repeat_that_is_not_read_shows_once() {
    let zones = Test::new();
    let cal = parse(&ics(&event(
        ":20240101T100000Z",
        "RRULE:FREQ=HOURLY;COUNT=5\r\n",
    )));
    assert_eq!(
        cal.events[0].unsupported,
        Some("a repeat by the hour or less")
    );
    assert_eq!(expand(&cal, &zones, ALL).instances.len(), 1);
}

#[test]
fn an_event_in_a_zone_the_caller_lacks_is_left_out_alone() {
    let zones = Test::new();
    let bad = event(";TZID=Mars/Olympus:20240101T100000", "");
    let good = event(":20240101T100000Z", "").replace("u1", "u2");
    let cal = parse(&ics(&format!("{bad}{good}")));
    let out = expand(&cal, &zones, ALL);
    assert_eq!(out.instances.len(), 1);
    assert_eq!(out.skipped.len(), 1);
    assert_eq!(out.skipped[0].0, 0);
    assert_eq!(out.skipped[0].1, Error::UnknownZone("Mars/Olympus".into()));
}

#[test]
fn events_come_back_in_order_of_their_starts() {
    let zones = Test::new();
    let a = event(":20240105T100000Z", "");
    let b = event(":20240102T100000Z", "").replace("u1", "u2");
    let cal = parse(&ics(&format!("{a}{b}")));
    let found = expand(&cal, &zones, ALL).instances;
    assert_eq!(found.iter().map(|n| n.event).collect::<Vec<_>>(), [1, 0]);
}

#[test]
fn bad_dates_are_errors() {
    for start in [
        ":20241301T000000Z",
        ":20240230T000000Z",
        ":20240101T240000Z",
        ":20240101T0000Z",
        ":2024-01-01",
        ";VALUE=DATE:2024011",
    ] {
        let text = ics(&event(start, ""));
        assert!(
            matches!(
                Calendar::parse(text.as_bytes(), &Limits::default()),
                Err(Error::Bad { .. })
            ),
            "{start}"
        );
    }
}
