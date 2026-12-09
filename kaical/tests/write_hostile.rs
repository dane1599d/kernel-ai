//! What a page, an invite or an address book can hand the writer: line
//! breaks and markup in text, quotes and lines in parameters, names that
//! aren't names, and values too large. Nothing it writes reads back as
//! more, or other, than was given; what it can't write safely it refuses.

#[path = "../../testkit/hostile.rs"]
mod hostile;

use kaical::ical::End;
use kaical::write::{self, WriteError, Writer};
use kaical::{Calendar, Contact, Event, Limits, When, vcard};
use tzcore::DateTime;

fn stamp() -> DateTime {
    DateTime::date(2024, 5, 1).at(12, 0, 0)
}

fn ev(uid: &str) -> Event {
    Event {
        line: 0,
        uid: uid.into(),
        summary: String::new(),
        description: String::new(),
        location: String::new(),
        start: When::Utc(DateTime::date(2024, 5, 2).at(9, 0, 0)),
        end: End::None,
        rule: None,
        unsupported: None,
        rdates: Vec::new(),
        exdates: Vec::new(),
        recurrence_id: None,
    }
}

fn write_read(events: &[Event]) -> (String, Vec<Event>) {
    let text = write::ics("p", None, events, &stamp(), &Limits::default()).unwrap();
    let mut back = Calendar::parse(text.as_bytes(), &Limits::default())
        .unwrap()
        .events;
    for e in &mut back {
        e.line = 0;
    }
    (text, back)
}

/// How many physical lines start with `what`.
fn starting(text: &str, what: &str) -> usize {
    text.split("\r\n").filter(|l| l.starts_with(what)).count()
}

#[test]
fn line_breaks_in_text_are_escaped_never_a_new_property() {
    let mut e = ev("x");
    e.summary = "a\r\nDTSTART:19700101T000000Z\r\nBEGIN:VEVENT".into();
    e.description = "lone\rCR\nand LF\r\n\r\nUID:evil".into();
    e.location = "\rEND:VCALENDAR\r".into();
    let (text, back) = write_read(&[e]);
    assert_eq!(starting(&text, "BEGIN:VEVENT"), 1);
    assert_eq!(starting(&text, "DTSTART"), 1);
    assert_eq!(starting(&text, "UID"), 1);
    assert_eq!(back.len(), 1);
    // CRLF and a lone CR are each one line break, read back as LF.
    assert_eq!(back[0].summary, "a\nDTSTART:19700101T000000Z\nBEGIN:VEVENT");
    assert_eq!(back[0].description, "lone\nCR\nand LF\n\nUID:evil");
    assert_eq!(back[0].location, "\nEND:VCALENDAR\n");
    assert_eq!(back[0].uid, "x");
    // A NOTE too.
    let card = Contact {
        version: 4,
        name: "n".into(),
        note: "x\r\nEND:VCARD\rBEGIN:VCARD".into(),
        ..Contact::default()
    };
    let text = write::vcf(std::slice::from_ref(&card), &Limits::default()).unwrap();
    let back = vcard::parse(text.as_bytes(), &Limits::default()).unwrap();
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].note, "x\nEND:VCARD\nBEGIN:VCARD");
}

#[test]
fn end_vevent_in_a_value_is_text() {
    let mut a = ev("a");
    a.summary = "END:VEVENT".into();
    a.description = "x\nEND:VEVENT\nBEGIN:VEVENT\nUID:b".into();
    let b = ev("b");
    let (_, back) = write_read(&[a.clone(), b.clone()]);
    let a = Event {
        description: "x\nEND:VEVENT\nBEGIN:VEVENT\nUID:b".into(),
        ..a
    };
    assert_eq!(back, [a, b]);
}

#[test]
fn other_controls_are_refused_not_written() {
    for c in ['\0', '\x01', '\x0b', '\x0c', '\x1b', '\x7f'] {
        let mut e = ev("x");
        e.summary = format!("a{c}b");
        let err = write::ics("p", None, &[e], &stamp(), &Limits::default()).unwrap_err();
        assert_eq!(
            err,
            WriteError::Control("SUMMARY".into()),
            "U+{:04X}",
            c as u32
        );
    }
    // A tab is TEXT, and stays.
    let mut e = ev("x");
    e.summary = "a\tb".into();
    assert_eq!(write_read(std::slice::from_ref(&e)).1, [e]);
    // A raw value takes no control at all, a line break least of all.
    let card = Contact {
        version: 4,
        name: "n".into(),
        birthday: Some("1985\r\nNOTE:x".into()),
        ..Contact::default()
    };
    assert_eq!(
        write::vcf(&[card], &Limits::default()),
        Err(WriteError::Control("BDAY".into()))
    );
}

#[test]
fn a_dquote_or_a_control_in_a_parameter_is_refused() {
    let mut w = Writer::new(Limits::default());
    w.begin("VCALENDAR").unwrap();
    for bad in [
        "Ana \"the\" Ng",
        "a\r\nBEGIN:VEVENT",
        "a\nb",
        "a\rb",
        "\"",
        "a\0",
    ] {
        assert_eq!(
            w.text("ATTENDEE", &[("CN", &[bad])], "mailto:a@x"),
            Err(WriteError::Param("CN".into())),
            "{bad:?}"
        );
    }
    // The zone of a time is a parameter too.
    let mut e = ev("x");
    e.start = When::Zoned {
        tzid: "Evil\"\r\nBEGIN:VEVENT".into(),
        wall: DateTime::date(2024, 1, 1).at(9, 0, 0),
    };
    assert_eq!(
        write::ics("p", None, &[e], &stamp(), &Limits::default()),
        Err(WriteError::Param("TZID".into()))
    );
    // Nothing failed was written.
    w.end().unwrap();
    assert_eq!(w.finish().unwrap(), "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n");
}

#[test]
fn a_begin_in_a_parameter_is_a_quoted_value() {
    let mut w = Writer::new(Limits::default());
    w.begin("VCALENDAR").unwrap();
    w.begin("VEVENT").unwrap();
    w.text("UID", &[], "x").unwrap();
    w.raw("DTSTART", &[], "20240101T000000Z").unwrap();
    w.raw(
        "ATTENDEE",
        &[("CN", &[":BEGIN:VEVENT"]), ("X-Y", &["END:VCALENDAR;x,y"])],
        "mailto:a@x",
    )
    .unwrap();
    w.end().unwrap();
    w.end().unwrap();
    let text = w.finish().unwrap();
    assert!(
        text.contains("ATTENDEE;CN=\":BEGIN:VEVENT\";X-Y=\"END:VCALENDAR;x,y\":mailto:a@x\r\n"),
        "{text}"
    );
    let cal = Calendar::parse(text.as_bytes(), &Limits::default()).unwrap();
    assert_eq!(cal.events.len(), 1);
    let props = kaical::lines::read(&text, &Limits::default()).unwrap();
    let attendee = props.iter().find(|p| p.name == "ATTENDEE").unwrap();
    assert_eq!(attendee.param("CN"), Some(":BEGIN:VEVENT"));
    assert_eq!(attendee.param("X-Y"), Some("END:VCALENDAR;x,y"));
}

#[test]
fn names_must_be_tokens() {
    let mut w = Writer::new(Limits::default());
    w.begin("VCALENDAR").unwrap();
    for bad in [
        "X NAME",
        "",
        "X:Y",
        "X;Y",
        "SUMMARY\r\nBEGIN",
        "Ä",
        "X.Y",
        "BEGIN",
        "end",
    ] {
        assert_eq!(
            w.text(bad, &[], "v"),
            Err(WriteError::Name(bad.into())),
            "{bad:?}"
        );
    }
    assert_eq!(
        w.text("X-A", &[("P Q", &["v"])], "v"),
        Err(WriteError::Name("P Q".into()))
    );
    assert_eq!(
        w.text("X-A", &[("P=Q", &["v"])], "v"),
        Err(WriteError::Name("P=Q".into()))
    );
    assert_eq!(
        w.begin("VEVENT\r\nX"),
        Err(WriteError::Name("VEVENT\r\nX".into()))
    );
    w.text("X-KAI-1", &[("X-P-2", &["v"])], "v").unwrap();
}

#[test]
fn ten_megabytes_of_description_is_refused_before_it_is_copied() {
    let mut e = ev("x");
    e.description = "d".repeat(10 << 20);
    let (r, peak) = hostile::peak_alloc(|| {
        write::ics(
            "p",
            None,
            std::slice::from_ref(&e),
            &stamp(),
            &Limits::default(),
        )
    });
    assert_eq!(r, Err(WriteError::TooLong("DESCRIPTION".into())));
    assert!(peak < 64 << 10, "{peak} bytes");
    // Escapes count: a value that fits only unescaped is refused too.
    let limits = Limits::default();
    e.description = ",".repeat(limits.max_line / 2 + 1);
    let (r, peak) =
        hostile::peak_alloc(|| write::ics("p", None, std::slice::from_ref(&e), &stamp(), &limits));
    assert_eq!(r, Err(WriteError::TooLong("DESCRIPTION".into())));
    assert!(peak < 4096, "counted, not copied: {peak} bytes");
    // The longest line the reader takes is written, and read back.
    e.description = "d".repeat(limits.max_line - "DESCRIPTION:".len());
    let (_, back) = write_read(std::slice::from_ref(&e));
    assert_eq!(back, [e]);
}

#[test]
fn the_reader_s_other_limits_hold_for_the_writer() {
    let events: Vec<Event> = (0..4).map(|i| ev(&format!("{i}"))).collect();
    let few = Limits {
        max_items: 3,
        ..Limits::default()
    };
    assert_eq!(
        write::ics("p", None, &events, &stamp(), &few),
        Err(WriteError::TooMany {
            what: "events or cards",
            max: 3
        })
    );
    let small = Limits {
        max_bytes: 300,
        ..Limits::default()
    };
    assert_eq!(
        write::ics("p", None, &events, &stamp(), &small),
        Err(WriteError::TooBig { max: 300 })
    );
    let lines = Limits {
        max_properties: 10,
        ..Limits::default()
    };
    assert!(matches!(
        write::ics("p", None, &events, &stamp(), &lines),
        Err(WriteError::TooMany { what: "lines", .. })
    ));
    let mut w = Writer::new(Limits {
        max_depth: 2,
        ..Limits::default()
    });
    w.begin("VCALENDAR").unwrap();
    w.begin("VEVENT").unwrap();
    assert_eq!(w.begin("VALARM"), Err(WriteError::TooDeep));
    // At each limit exactly, the file is written and read.
    let text = write::ics("p", None, &events[..3], &stamp(), &few).unwrap();
    assert_eq!(
        Calendar::parse(text.as_bytes(), &few).unwrap().events.len(),
        3
    );
    let exact = Limits {
        max_bytes: text.len(),
        ..few
    };
    let again = write::ics("p", None, &events[..3], &stamp(), &exact).unwrap();
    Calendar::parse(again.as_bytes(), &exact).unwrap();
}

#[test]
fn random_text_reads_back_as_written() {
    const BITS: [&str; 22] = [
        "a",
        " ",
        "\\",
        ";",
        ",",
        ":",
        "\"",
        "\n",
        "\r",
        "\r\n",
        "\t",
        "😀",
        "é",
        "漢",
        "END:VEVENT",
        "BEGIN:VCARD",
        "\\n",
        "\\N",
        "\u{2028}",
        "\u{feff}",
        "=",
        "  ",
    ];
    let mut rng = hostile::XorShift::new(0xCA1);
    let text = |rng: &mut hostile::XorShift| -> String {
        (0..rng.below(40))
            .map(|_| BITS[rng.below(BITS.len())])
            .collect()
    };
    let lf = |s: String| s.replace("\r\n", "\n").replace('\r', "\n");
    for _ in 0..2_000 {
        let mut e = ev(&format!("u{}", rng.next()));
        e.summary = text(&mut rng);
        e.description = text(&mut rng);
        e.location = text(&mut rng);
        let (out, back) = write_read(std::slice::from_ref(&e));
        assert_eq!(back.len(), 1, "{out}");
        assert_eq!(back[0].summary, lf(e.summary.clone()));
        assert_eq!(back[0].description, lf(e.description.clone()));
        assert_eq!(back[0].location, lf(e.location.clone()));
        let card = Contact {
            version: 3,
            name: text(&mut rng) + "n",
            note: text(&mut rng),
            title: text(&mut rng),
            org: vec![text(&mut rng), text(&mut rng)],
            ..Contact::default()
        };
        let out = write::vcf(std::slice::from_ref(&card), &Limits::default()).unwrap();
        let back = vcard::parse(out.as_bytes(), &Limits::default()).unwrap();
        assert_eq!(back.len(), 1, "{out}");
        assert_eq!(back[0].note, lf(card.note.clone()));
        assert_eq!(back[0].title, lf(card.title.clone()));
        assert_eq!(
            back[0].org,
            card.org.iter().cloned().map(lf).collect::<Vec<_>>()
        );
    }
}

#[test]
fn writing_costs_about_the_file() {
    let events: Vec<Event> = (0..1_000)
        .map(|i| {
            let mut e = ev(&format!("{i}@kai"));
            e.description = "word ".repeat(100);
            e
        })
        .collect();
    let (text, peak) = hostile::peak_alloc(|| {
        write::ics("p", None, &events, &stamp(), &Limits::default()).unwrap()
    });
    // The file, grown by doubling, and one line's buffers at a time.
    assert!(peak < 3 * text.len(), "{peak} bytes for {}", text.len());
}
