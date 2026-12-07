//! Files made to hurt: each is refused with an error, and none panics or
//! hangs (a hang would be this test never ending).

mod common;

use common::*;
use kaical::{Calendar, Error, Limits, Window};

fn read(text: &str, limits: &Limits) -> Result<Calendar, Error> {
    Calendar::parse(text.as_bytes(), limits)
}

fn plain() -> String {
    ics(&event(":20240101T100000Z", ""))
}

#[test]
fn an_oversized_file_is_refused_before_it_is_read() {
    let limits = Limits {
        max_bytes: 100,
        ..Limits::default()
    };
    let big = plain();
    assert!(big.len() > 100);
    assert!(matches!(
        read(&big, &limits),
        Err(Error::TooBig { max: 100, .. })
    ));
    // And a megabyte of one line is refused whatever the file's limit is.
    let line = format!(
        "{}SUMMARY:{}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        &plain()[..plain().len() - 28],
        "x".repeat(1 << 20)
    );
    assert!(matches!(
        read(&line, &Limits::default()),
        Err(Error::LineTooLong { .. })
    ));
}

#[test]
fn a_line_folded_into_something_too_long_is_refused() {
    let limits = Limits {
        max_line: 100,
        ..Limits::default()
    };
    let mut text = String::from("BEGIN:VCALENDAR\r\nX-LONG:");
    for _ in 0..100 {
        text.push_str("\r\n abcdefghijklmnopqrst");
    }
    text.push_str("\r\nEND:VCALENDAR\r\n");
    assert!(matches!(
        read(&text, &limits),
        Err(Error::LineTooLong { .. })
    ));
}

#[test]
fn too_many_properties_events_or_levels_are_refused() {
    let few = Limits {
        max_properties: 10,
        ..Limits::default()
    };
    let many: String = (0..20).map(|n| format!("X-{n}:v\r\n")).collect();
    let text = format!("BEGIN:VCALENDAR\r\n{many}END:VCALENDAR\r\n");
    assert!(matches!(
        read(&text, &few),
        Err(Error::TooMany {
            what: "lines",
            max: 10
        })
    ));

    let two = Limits {
        max_items: 2,
        ..Limits::default()
    };
    let events: String = (0..3).map(|_| event(":20240101T100000Z", "")).collect();
    assert!(matches!(
        read(&ics(&events), &two),
        Err(Error::TooMany {
            what: "events",
            max: 2
        })
    ));

    // Deep nesting: 10,000 levels, refused at the eighth open block.
    let deep = format!("BEGIN:VCALENDAR\r\n{}", "BEGIN:X-A\r\n".repeat(10_000));
    assert!(matches!(
        read(&deep, &Limits::default()),
        Err(Error::TooDeep { line: 9 })
    ));
}

#[test]
fn bad_escapes_and_unbalanced_blocks_are_refused() {
    for summary in ["a\\qb", "ends\\", "a\\", "\\ "] {
        let text = ics(&event(
            ":20240101T100000Z",
            &format!("SUMMARY:{summary}\r\n"),
        ));
        assert!(
            matches!(
                read(&text, &Limits::default()),
                Err(Error::BadEscape { .. })
            ),
            "{summary:?}"
        );
    }
    let wrong_end = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
    assert!(matches!(
        read(wrong_end, &Limits::default()),
        Err(Error::Unbalanced { line: 3 })
    ));
    let unclosed = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\n";
    assert!(matches!(
        read(unclosed, &Limits::default()),
        Err(Error::Unbalanced { .. })
    ));
    let early_end = "END:VCALENDAR\r\n";
    assert!(matches!(
        read(early_end, &Limits::default()),
        Err(Error::Unbalanced { .. })
    ));
    assert!(matches!(
        read("BEGIN:VCARD\r\nEND:VCARD\r\n", &Limits::default()),
        Err(Error::Bad { .. })
    ));
    assert!(matches!(
        read("just some text", &Limits::default()),
        Err(Error::Bad { .. })
    ));
    assert!(matches!(
        read("", &Limits::default()),
        Err(Error::Bad { .. })
    ));
}

#[test]
fn bytes_that_are_not_text_are_refused() {
    assert_eq!(
        Calendar::parse(b"BEGIN:VCALENDAR\xff\xfe\r\n", &Limits::default()),
        Err(Error::NotText)
    );
    assert_eq!(
        Calendar::parse(b"BEGIN:VCALENDAR\0\r\n", &Limits::default()),
        Err(Error::NotText)
    );
}

#[test]
fn a_repeat_that_reaches_nothing_is_endless_not_a_hang() {
    // 31 February: no day ever matches, so the rule would step for ever.
    let zones = Test::new();
    let cal = parse(&ics(&event(
        ":20240101T100000Z",
        "RRULE:FREQ=DAILY;BYMONTH=2;BYMONTHDAY=31\r\n",
    )));
    let far = Window {
        from: 0,
        to: 253_402_300_799, // the year 9999
    };
    let out = cal.expand(far, &zones, &Limits::default());
    assert!(matches!(out, Err(Error::Endless { .. })), "{out:?}");
    // The same rule over a year is simply empty.
    let year = Window {
        from: utc(2024, 1, 1, 0, 0),
        to: utc(2025, 1, 1, 0, 0),
    };
    assert!(expand(&cal, &zones, year).instances.is_empty());
}

#[test]
fn a_repeat_with_no_end_is_cut_at_the_instance_limit() {
    let zones = Test::new();
    let cal = parse(&ics(&event(":20240101T100000Z", "RRULE:FREQ=DAILY\r\n")));
    let century = Window {
        from: utc(2024, 1, 1, 0, 0),
        to: utc(2124, 1, 1, 0, 0),
    };
    let out = cal.expand(century, &zones, &Limits::default());
    assert!(
        matches!(
            out,
            Err(Error::TooMany {
                what: "instances",
                ..
            })
        ),
        "{out:?}"
    );
    // A lower limit cuts it sooner, and a high COUNT is no way round it.
    let few = Limits {
        max_instances: 5,
        ..Limits::default()
    };
    let counted = parse(&ics(&event(
        ":20240101T100000Z",
        "RRULE:FREQ=DAILY;COUNT=4000000000\r\n",
    )));
    assert!(matches!(
        counted.expand(century, &zones, &few),
        Err(Error::TooMany { .. })
    ));
}

#[test]
fn many_events_cannot_add_up_past_the_instance_limit() {
    let zones = Test::new();
    let events: String = (0..50)
        .map(|n| {
            event(":20240101T100000Z", "RRULE:FREQ=DAILY;COUNT=100\r\n")
                .replace("u1", &format!("u{n}"))
        })
        .collect();
    let cal = parse(&ics(&events));
    let limits = Limits {
        max_instances: 1_000,
        ..Limits::default()
    };
    let out = cal.expand(ALL, &zones, &limits);
    assert!(
        matches!(
            out,
            Err(Error::TooMany {
                what: "instances",
                max: 1_000
            })
        ),
        "{out:?}"
    );
}

#[test]
fn malformed_rules_are_errors() {
    for rule in [
        "FREQ=DAILY;COUNT=3;UNTIL=20240201T000000Z",
        "FREQ=DAILY;INTERVAL=0",
        "FREQ=DAILY;INTERVAL=4000000000",
        "FREQ=DAILY;COUNT=0",
        "COUNT=3",
        "FREQ=FORTNIGHTLY",
        "FREQ=WEEKLY;BYDAY=XX",
        "FREQ=WEEKLY;BYDAY=",
        "FREQ=WEEKLY;BYDAY=0MO",
        "FREQ=WEEKLY;BYDAY=99MO",
        "FREQ=MONTHLY;BYMONTHDAY=0",
        "FREQ=MONTHLY;BYMONTHDAY=32",
        "FREQ=YEARLY;BYMONTH=13",
        "FREQ=MONTHLY;BYSETPOS=0",
        "FREQ=DAILY;FREQ=DAILY",
        "FREQ=DAILY;COUNT=x",
        "FREQ",
        "FREQ=DAILY;UNTIL=soon",
    ] {
        let text = ics(&event(":20240101T100000Z", &format!("RRULE:{rule}\r\n")));
        assert!(
            matches!(read(&text, &Limits::default()), Err(Error::Bad { .. })),
            "{rule}"
        );
    }
}

/// Bytes a line is made of: escapes, separators, quotes and breaks.
const SPECIAL: &[u8] = b"\\;:,=\r\n\" ";

/// A short deterministic generator.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
}

#[test]
fn damaged_files_never_panic() {
    let zones = Test::new();
    let seed = ics(&format!(
        "{}{}",
        event(
            ";TZID=US/Old:19970902T090000",
            "RRULE:FREQ=MONTHLY;BYDAY=-2MO;COUNT=6\r\nEXDATE:19971020T090000\r\nDURATION:PT1H\r\n"
        ),
        event(
            ":20240101T100000Z",
            "RRULE:FREQ=WEEKLY;BYDAY=MO,WE;UNTIL=20250101T000000Z\r\nRDATE:20240301T100000Z\r\n"
        ),
    ));
    let limits = Limits {
        max_periods: 3_000,
        max_instances: 500,
        ..Limits::default()
    };
    let window = Window {
        from: utc(1997, 1, 1, 0, 0),
        to: utc(2030, 1, 1, 0, 0),
    };
    let mut rng = Lcg(7);
    for _ in 0..3_000 {
        let mut bytes = seed.clone().into_bytes();
        for _ in 0..1 + rng.next() % 6 {
            let at = rng.next() as usize % bytes.len();
            match rng.next() % 4 {
                0 => bytes[at] = rng.next() as u8,
                1 => bytes[at] = SPECIAL[rng.next() as usize % SPECIAL.len()],
                2 => {
                    bytes.remove(at);
                }
                _ => bytes.insert(at, b"0123ZT-+PD"[rng.next() as usize % 10]),
            }
        }
        if let Ok(cal) = Calendar::parse(&bytes, &limits) {
            let _ = cal.expand(window, &zones, &limits);
        }
    }
}
