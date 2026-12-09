//! World clocks, over zones built from POSIX TZ strings.

use kaialarm::{Day, MAX_CLOCKS, MAX_LABEL, WorldClocks, WorldError, offset_text};
use tzcore::{DateTime, Zone};

fn utc(y: i32, mo: u8, d: u8, h: u8, mi: u8) -> i64 {
    DateTime::date(y, mo, d).at(h, mi, 0).seconds()
}

fn z(rule: &str) -> Zone {
    Zone::from_rule(rule).unwrap()
}

const NY: &str = "EST5EDT,M3.2.0,M11.1.0";
const BERLIN: &str = "CET-1CEST,M3.5.0,M10.5.0/3";
const CHATHAM: &str = "CHAST-12:45CHADT,M9.5.0/2:45,M4.1.0/3:45";
const NZ: &str = "NZST-12NZDT,M9.5.0,M4.1.0/3";

fn one(name: &str, rule: &str, home: &str, at: i64) -> (String, String, u8, u8, Day) {
    let mut w = WorldClocks::new();
    w.add(name, name, z(rule)).unwrap();
    let rows = w.rows(&z(home), at);
    let r = &rows[0];
    (r.offset_text(), r.day.text(), r.hour, r.minute, r.day)
}

#[test]
fn offsets_read_as_a_person_says_them() {
    for (m, text) in [
        (0, "same time"),
        (300, "+5 h"),
        (-300, "-5 h"),
        (-210, "-3 h 30 min"),
        (45, "+45 min"),
        (-45, "-45 min"),
        (765, "+12 h 45 min"),
        (1560, "+26 h"),
        (-1560, "-26 h"),
        (1, "+1 min"),
        (i32::MIN, "-35791394 h 8 min"),
    ] {
        assert_eq!(offset_text(m), text, "{m}");
    }
}

#[test]
fn plus_14_and_minus_12_side_by_side() {
    // 11:00 UTC: Baker Island (UTC-12) is 23:00 on the 14th, Kiritimati
    // (UTC+14) 01:00 on the 16th, two days on.
    let at = utc(2024, 6, 15, 11, 0);
    let (off, day, h, m, d) = one("Pacific/Kiritimati", "LINT-14", "BIT12", at);
    assert_eq!(
        (off.as_str(), day.as_str(), h, m),
        ("+26 h", "in 2 days", 1, 0)
    );
    assert_eq!(d, Day::Other(2));
    let (off, day, h, m, d) = one("Etc/GMT+12", "BIT12", "LINT-14", at);
    assert_eq!(
        (off.as_str(), day.as_str(), h, m),
        ("-26 h", "2 days ago", 23, 0)
    );
    assert_eq!(d, Day::Other(-2));
    // At noon the same pair is one day apart.
    let (_, day, h, _, _) = one(
        "Pacific/Kiritimati",
        "LINT-14",
        "BIT12",
        utc(2024, 6, 15, 12, 0),
    );
    assert_eq!((day.as_str(), h), ("tomorrow", 2));
    let (_, day, h, _, _) = one("Etc/GMT+12", "BIT12", "LINT-14", utc(2024, 6, 15, 12, 0));
    assert_eq!((day.as_str(), h), ("yesterday", 0));
    // And the same time zone is the same day.
    let (off, day, _, _, _) = one("X", "BIT12", "BIT12", at);
    assert_eq!((off.as_str(), day.as_str()), ("same time", "today"));
}

#[test]
fn a_forty_five_minute_offset() {
    // Chatham, UTC+12:45 in June, the day after 12:00 UTC.
    let at = utc(2024, 6, 15, 12, 0);
    let (off, day, h, m, _) = one("Pacific/Chatham", CHATHAM, "UTC0", at);
    assert_eq!(
        (off.as_str(), day.as_str(), h, m),
        ("+12 h 45 min", "tomorrow", 0, 45)
    );
    // From New Zealand it is 45 minutes; from Kathmandu 7 hours.
    assert_eq!(one("c", CHATHAM, NZ, at).0, "+45 min");
    assert_eq!(one("c", CHATHAM, "NPT-5:45", at).0, "+7 h");
    // From Chatham, UTC is 12 h 45 min behind.
    assert_eq!(one("u", "UTC0", CHATHAM, at).0, "-12 h 45 min");
    // Newfoundland in winter is 3 h 30 min behind UTC.
    let nfld = "NST3:30NDT,M3.2.0,M11.1.0";
    assert_eq!(
        one("n", nfld, "UTC0", utc(2024, 1, 15, 12, 0)).0,
        "-3 h 30 min"
    );
    assert_eq!(
        one("n", nfld, "UTC0", utc(2024, 7, 15, 12, 0)).0,
        "-2 h 30 min"
    );
}

#[test]
fn a_dst_change_in_one_zone_between_the_two_moves_the_offset_that_day() {
    let berlin = |at| one("Europe/Berlin", BERLIN, NY, at).0;
    assert_eq!(berlin(utc(2024, 3, 9, 12, 0)), "+6 h");
    // The US changes first (2024-03-10 07:00 UTC): five hours until the EU
    // does (03-31 01:00 UTC): then six again.
    assert_eq!(berlin(utc(2024, 3, 10, 6, 59)), "+6 h");
    assert_eq!(berlin(utc(2024, 3, 10, 7, 0)), "+5 h");
    assert_eq!(berlin(utc(2024, 3, 31, 0, 59)), "+5 h");
    assert_eq!(berlin(utc(2024, 3, 31, 1, 0)), "+6 h");
    // The clock time itself steps on its own change: 00:59 UTC Berlin is
    // 01:59, an hour later 03:00.
    let mut w = WorldClocks::new();
    w.add("b", "Berlin", z(BERLIN)).unwrap();
    let home = z(NY);
    let r = &w.rows(&home, utc(2024, 3, 31, 0, 59))[0].clone();
    assert_eq!((r.hour, r.minute), (1, 59));
    let r = &w.rows(&home, utc(2024, 3, 31, 1, 0))[0].clone();
    assert_eq!((r.hour, r.minute), (3, 0));
    // Southern hemisphere against northern in the weeks the two disagree.
    assert_eq!(one("s", NZ, BERLIN, utc(2024, 3, 25, 0, 0)).0, "+12 h");
    assert_eq!(one("s", NZ, BERLIN, utc(2024, 4, 1, 0, 0)).0, "+11 h");
    assert_eq!(one("s", NZ, BERLIN, utc(2024, 4, 8, 0, 0)).0, "+10 h");
}

#[test]
fn the_day_marker_follows_the_persons_own_date() {
    // New York 22:00 on the 15th: Berlin has gone past midnight, Honolulu has not.
    let at = utc(2024, 6, 16, 2, 0);
    assert_eq!(one("b", BERLIN, NY, at).1, "tomorrow");
    assert_eq!(one("h", "HST10", NY, at).1, "today");
    assert_eq!(one("h", "HST10", NY, utc(2024, 6, 16, 5, 0)).1, "yesterday");
    assert_eq!(one("n", NY, NY, at).1, "today");
}

#[test]
fn adding_reordering_and_removing() {
    let mut w = WorldClocks::new();
    assert!(w.is_empty());
    assert_eq!(w.rows(&z(NY), 0), vec![]);
    for (i, n) in ["a", "b", "c", "d"].iter().enumerate() {
        assert_eq!(w.add(n, &n.to_uppercase(), z("UTC0")), Ok(i));
    }
    let names = |w: &WorldClocks| {
        (0..w.len())
            .map(|i| w.get(i).unwrap().0.to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&w), ["a", "b", "c", "d"]);
    assert_eq!(w.move_to(3, 0), Ok(0));
    assert_eq!(names(&w), ["d", "a", "b", "c"]);
    assert_eq!(w.move_to(0, 2), Ok(2));
    assert_eq!(names(&w), ["a", "b", "d", "c"]);
    assert_eq!(w.move_to(1, 1), Ok(1), "the same place is no change");
    assert_eq!(names(&w), ["a", "b", "d", "c"]);
    assert_eq!(w.move_to(0, 99), Ok(3), "past the end is the end");
    assert_eq!(names(&w), ["b", "d", "c", "a"]);
    assert_eq!(w.move_to(0, usize::MAX), Ok(3));
    assert_eq!(w.move_to(4, 0), Err(WorldError::NoSuchClock));
    assert_eq!(w.move_to(usize::MAX, 0), Err(WorldError::NoSuchClock));
    assert_eq!(w.remove(4), Err(WorldError::NoSuchClock));
    assert_eq!(w.remove(1), Ok(()));
    assert_eq!(names(&w), ["d", "a", "b"]);
    assert_eq!(w.get(3), None);
    // A removed one can be added again.
    assert_eq!(w.add("c", "C", z("UTC0")), Ok(3));
    // The rows come in the list's order, labelled.
    let rows = w.rows(&z("UTC0"), 0);
    assert_eq!(
        rows.iter().map(|r| r.label).collect::<Vec<_>>(),
        ["D", "A", "B", "C"]
    );
    w.clear();
    assert!(w.is_empty());
    assert_eq!(w.move_to(0, 0), Err(WorldError::NoSuchClock));
}

#[test]
fn no_duplicates_and_thirty_two_at_most() {
    let mut w = WorldClocks::new();
    assert_eq!(w.add("Europe/Berlin", "Berlin", z(BERLIN)), Ok(0));
    for dup in [
        "Europe/Berlin",
        "europe/berlin",
        "  EUROPE/BERLIN ",
        "Europe/Berlin\u{a0}",
    ] {
        let r = w.add(dup, "Again", z(BERLIN));
        assert_eq!(r, Err(WorldError::Duplicate), "{dup:?}");
    }
    // Two labels for the same rules but different names are two clocks.
    assert_eq!(w.add("Europe/Paris", "Paris", z(BERLIN)), Ok(1));
    for i in 2..MAX_CLOCKS {
        assert_eq!(w.add(&format!("Zone/{i}"), "x", z("UTC0")), Ok(i));
    }
    assert_eq!(w.len(), MAX_CLOCKS);
    assert_eq!(w.add("Zone/33", "x", z("UTC0")), Err(WorldError::Full));
    assert_eq!(
        w.add("Europe/Berlin", "x", z("UTC0")),
        Err(WorldError::Full)
    );
    assert_eq!(w.len(), MAX_CLOCKS);
    w.remove(0).unwrap();
    assert_eq!(w.add("Zone/33", "x", z("UTC0")), Ok(MAX_CLOCKS - 1));
    assert_eq!(w.rows(&z(NY), 0).len(), MAX_CLOCKS);
}

#[test]
fn text_is_capped_and_plain() {
    let mut w = WorldClocks::new();
    let kb = "x".repeat(1024);
    assert_eq!(w.add("A", &kb, z("UTC0")), Err(WorldError::TooLong));
    assert_eq!(w.add(&kb, "A", z("UTC0")), Err(WorldError::TooLong));
    assert_eq!(
        w.add("A", &"x".repeat(MAX_LABEL + 1), z("UTC0")),
        Err(WorldError::TooLong)
    );
    assert_eq!(w.add("A", &"x".repeat(MAX_LABEL), z("UTC0")), Ok(0));
    // Bytes, not characters: 22 three-byte letters are 66.
    assert_eq!(
        w.add("B", &"漢".repeat(22), z("UTC0")),
        Err(WorldError::TooLong)
    );
    assert_eq!(w.add("B", &"漢".repeat(21), z("UTC0")), Ok(1));
    for bad in [
        "",
        " ",
        "\t",
        "a\nb",
        "a\u{0}b",
        "\u{7f}",
        "\u{202e}x\u{0085}",
    ] {
        assert_eq!(
            w.add("C", bad, z("UTC0")),
            Err(WorldError::BadText),
            "{bad:?}"
        );
        assert_eq!(
            w.add(bad, "C", z("UTC0")),
            Err(WorldError::BadText),
            "{bad:?}"
        );
    }
    assert_eq!(w.len(), 2);
    // Surrounding spaces go; the label is kept as written inside.
    assert_eq!(w.add("  D  ", "  Day  trip ", z("UTC0")), Ok(2));
    assert_eq!(w.get(2), Some(("D", "Day  trip")));
}

#[test]
fn a_moment_at_either_end_of_the_clock_is_no_panic() {
    let mut w = WorldClocks::new();
    w.add("a", "A", z(BERLIN)).unwrap();
    w.add("b", "B", z(CHATHAM)).unwrap();
    for at in [
        i64::MIN,
        i64::MIN + 1,
        -1,
        0,
        i64::MAX,
        i64::MAX - 1,
        1 << 41,
    ] {
        let rows = w.rows(&z(NY), at);
        assert_eq!(rows.len(), 2);
        for r in rows {
            assert!(r.hour < 24 && r.minute < 60);
        }
    }
}
