//! What RFC 5545 and RFC 6350 ask of a writer beyond its lines: RRULE's
//! COUNT and UNTIL, vCard 4's text and TEL, kinds and trimmed values as the
//! reader reads them, and the limits a parameter or a duration meets.

#[path = "../../testkit/hostile.rs"]
mod hostile;

use kaical::ical::End;
use kaical::rrule::{Freq, Rule};
use kaical::write::{self, WriteError, Writer};
use kaical::{Calendar, Contact, Event, Labeled, Limits, When, vcard};
use tzcore::DateTime;

fn at(y: i32, m: u8, d: u8, h: u8) -> DateTime {
    DateTime::date(y, m, d).at(h, 0, 0)
}

fn ev(start: When, rule: Option<Rule>) -> Event {
    Event {
        line: 0,
        uid: "u".into(),
        summary: String::new(),
        description: String::new(),
        location: String::new(),
        start,
        end: End::None,
        rule,
        unsupported: None,
        rdates: Vec::new(),
        exdates: Vec::new(),
        recurrence_id: None,
    }
}

fn daily(count: Option<u32>, until: Option<When>) -> Option<Rule> {
    Some(Rule {
        freq: Freq::Daily,
        interval: 1,
        count,
        until,
        by_month: Vec::new(),
        by_month_day: Vec::new(),
        by_day: Vec::new(),
        by_set_pos: Vec::new(),
        wkst: 1,
    })
}

fn write(e: &Event) -> Result<String, WriteError> {
    write::ics(
        "p",
        None,
        std::slice::from_ref(e),
        &at(2024, 1, 1, 0),
        &Limits::default(),
    )
}

fn round(e: &Event) {
    let text = write(e).unwrap();
    let mut back = Calendar::parse(text.as_bytes(), &Limits::default())
        .unwrap()
        .events;
    back[0].line = 0;
    assert_eq!(back, std::slice::from_ref(e), "{text}");
}

#[test]
fn count_and_until_together_are_refused() {
    let e = ev(
        When::Utc(at(2024, 1, 1, 9)),
        daily(Some(3), Some(When::Utc(at(2024, 2, 1, 0)))),
    );
    assert!(matches!(write(&e), Err(WriteError::Bad { .. })));
    // As the reader refuses them.
    let file = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:u\r\nDTSTART:20240101T090000Z\r\n\
                RRULE:FREQ=DAILY;COUNT=3;UNTIL=20240201T000000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    assert!(Calendar::parse(file.as_bytes(), &Limits::default()).is_err());
    round(&ev(When::Utc(at(2024, 1, 1, 9)), daily(Some(3), None)));
}

#[test]
fn until_is_utc_for_a_zoned_or_utc_start_and_a_date_for_a_date_start() {
    let zoned = |h| When::Zoned {
        tzid: "Europe/Berlin".into(),
        wall: at(2024, 1, 1, h),
    };
    let utc = When::Utc(at(2024, 6, 1, 0));
    let date = When::Date(DateTime::date(2024, 6, 1));
    let floating = When::Floating(at(2024, 6, 1, 0));
    let taken = [
        (zoned(9), utc.clone()),
        (When::Utc(at(2024, 1, 1, 9)), utc.clone()),
        (When::Date(DateTime::date(2024, 1, 1)), date.clone()),
        (When::Floating(at(2024, 1, 1, 9)), floating.clone()),
    ];
    for (start, until) in taken {
        round(&ev(start, daily(None, Some(until))));
    }
    let refused = [
        (zoned(9), zoned(23)),
        (zoned(9), floating.clone()),
        (zoned(9), date.clone()),
        (When::Date(DateTime::date(2024, 1, 1)), utc.clone()),
        (When::Date(DateTime::date(2024, 1, 1)), floating.clone()),
        (When::Utc(at(2024, 1, 1, 9)), floating.clone()),
        (When::Utc(at(2024, 1, 1, 9)), date.clone()),
        (When::Floating(at(2024, 1, 1, 9)), utc),
        (When::Floating(at(2024, 1, 1, 9)), date),
    ];
    for (start, until) in refused {
        let e = ev(start.clone(), daily(None, Some(until.clone())));
        assert!(
            matches!(write(&e), Err(WriteError::Bad { .. })),
            "{start:?} until {until:?}"
        );
    }
}

#[test]
fn a_structured_value_takes_only_semicolons_or_commas() {
    let mut w = Writer::new(Limits::default());
    w.begin("VCARD").unwrap();
    for sep in ['\n', '\r', ':', '"', ' '] {
        assert!(
            matches!(
                w.texts("ORG", &[], &["a", "END:VCARD"], sep),
                Err(WriteError::Bad { .. })
            ),
            "{sep:?}"
        );
    }
    w.texts("CATEGORIES", &[], &["a", "b;c"], ',').unwrap();
    w.end().unwrap();
    assert_eq!(
        w.finish().unwrap(),
        "BEGIN:VCARD\r\nCATEGORIES:a,b\\;c\r\nEND:VCARD\r\n"
    );
}

fn card(version: u8) -> Contact {
    Contact {
        version,
        name: "Ana; Ng".into(),
        family: "Ng; Jr".into(),
        note: "a;b, c".into(),
        title: "x;y".into(),
        phones: vec![
            Labeled {
                kind: vec!["cell".into()],
                value: "tel:+1-555-0100;ext=5".into(),
            },
            Labeled {
                kind: vec![],
                value: "+1 555; 0100".into(),
            },
        ],
        ..Contact::default()
    }
}

fn round_card(c: &Contact) -> String {
    let text = write::vcf(std::slice::from_ref(c), &Limits::default()).unwrap();
    let back = vcard::parse(text.as_bytes(), &Limits::default()).unwrap();
    assert_eq!(back, std::slice::from_ref(c), "{text}");
    text
}

#[test]
fn vcard_4_text_has_no_semicolon_escape_and_tel_is_a_uri() {
    let text = round_card(&card(4)).replace("\r\n ", "");
    assert!(text.contains("\r\nFN:Ana; Ng\r\n"), "{text}");
    assert!(text.contains("\r\nNOTE:a;b\\, c\r\n"), "{text}");
    assert!(text.contains("\r\nTITLE:x;y\r\n"), "{text}");
    // A compound value still escapes it.
    assert!(text.contains("\r\nN:Ng\\; Jr;;;;\r\n"), "{text}");
    assert!(
        text.contains("\r\nTEL;TYPE=cell;VALUE=uri:tel:+1-555-0100;ext=5\r\n"),
        "{text}"
    );
    assert!(text.contains("\r\nTEL:+1 555; 0100\r\n"), "{text}");
    // 3.0 escapes it everywhere, and its TEL is text.
    let text = round_card(&card(3)).replace("\r\n ", "");
    assert!(text.contains("\r\nNOTE:a\\;b\\, c\r\n"), "{text}");
    assert!(
        text.contains("\r\nTEL;TYPE=cell:tel:+1-555-0100\\;ext=5\r\n"),
        "{text}"
    );
    // A backslash in a tel: URI would not come back.
    let mut bad = card(4);
    bad.phones[0].value = "tel:+1\\555".into();
    assert!(matches!(
        write::vcf(&[bad], &Limits::default()),
        Err(WriteError::Bad { .. })
    ));
}

#[test]
fn kinds_are_lowercase_and_url_and_bday_trimmed_as_the_reader_reads_them() {
    let c = Contact {
        version: 4,
        name: "n".into(),
        emails: vec![Labeled {
            kind: vec!["Work".into(), "PREF".into()],
            value: "a@x".into(),
        }],
        urls: vec![Labeled {
            kind: vec![],
            value: "  https://x.example/ ".into(),
        }],
        birthday: Some(" 1985-04-12\t".into()),
        ..Contact::default()
    };
    let text = write::vcf(std::slice::from_ref(&c), &Limits::default()).unwrap();
    assert!(text.contains("EMAIL;TYPE=work,pref:a@x\r\n"), "{text}");
    assert!(
        text.contains("URL:https://x.example/\r\nBDAY:1985-04-12\r\n"),
        "{text}"
    );
    let back = &vcard::parse(text.as_bytes(), &Limits::default()).unwrap()[0];
    assert_eq!(back.emails[0].kind, ["work", "pref"]);
    assert_eq!(back.urls[0].value, "https://x.example/");
    assert_eq!(back.birthday.as_deref(), Some("1985-04-12"));
    for kind in ["", "work,home"] {
        let mut bad = c.clone();
        bad.emails[0].kind = vec![kind.into()];
        assert!(
            matches!(
                write::vcf(&[bad], &Limits::default()),
                Err(WriteError::Bad { .. })
            ),
            "{kind:?}"
        );
    }
}

#[test]
fn a_version_3_card_always_has_an_n() {
    let mut c = Contact {
        version: 3,
        name: "Just A Name".into(),
        ..Contact::default()
    };
    let text = round_card(&c);
    assert!(text.contains("\r\nN:;;;;\r\n"), "{text}");
    c.version = 4;
    let text = round_card(&c);
    assert!(!text.contains("\r\nN:"), "{text}");
}

#[test]
fn durations_stop_where_the_reader_stops() {
    let start = When::Utc(at(2024, 1, 1, 0));
    let most = 1i64 << 40;
    for (days, secs) in [(most, 0), (0, most * 3600), (-most, 0)] {
        let mut e = ev(start.clone(), None);
        e.end = End::Duration { days, secs };
        round(&e);
    }
    for (days, secs) in [
        (most + 1, 0),
        (0, (most + 1) * 3600),
        (i64::MIN, 0),
        (0, i64::MAX),
    ] {
        let mut e = ev(start.clone(), None);
        e.end = End::Duration { days, secs };
        assert!(
            matches!(write(&e), Err(WriteError::Bad { .. })),
            "{days} {secs}"
        );
    }
}

#[test]
fn a_huge_parameter_is_refused_before_it_is_read() {
    let big = "x".repeat(10 << 20);
    let mut w = Writer::new(Limits::default());
    w.begin("VCALENDAR").unwrap();
    let (r, peak) = hostile::peak_alloc(|| w.text("X-A", &[("X-P", &["a", &big])], "v"));
    assert_eq!(r, Err(WriteError::TooLong("X-A".into())));
    assert!(peak < 4096, "{peak} bytes");
    // One just under the line cap is written.
    let room = Limits::default().max_line - "X-A;X-P=:v".len();
    w.text("X-A", &[("X-P", &[&big[..room]])], "v").unwrap();
}

#[test]
fn a_vcard_4_line_of_semicolons_fits_to_the_last_octet() {
    let limits = Limits::default();
    let c = Contact {
        version: 4,
        name: "n".into(),
        note: ";".repeat(limits.max_line - "NOTE:".len()),
        ..Contact::default()
    };
    round_card(&c);
}

#[test]
fn vcard_4_text_ends_with_its_card() {
    let mut w = Writer::new(Limits::default());
    write::card(
        &mut w,
        &Contact {
            version: 4,
            name: "n".into(),
            ..Contact::default()
        },
    )
    .unwrap();
    w.begin("VCALENDAR").unwrap();
    w.text("X-A", &[], "a;b").unwrap();
    w.end().unwrap();
    assert!(w.finish().unwrap().contains("\r\nX-A:a\\;b\r\n"));
}
