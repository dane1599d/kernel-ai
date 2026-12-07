//! RFC 5545 3.8.5.3's examples, as dates on the zone's wall clock, and the
//! daylight-saving change through tzcore.

mod common;

use common::*;
use kaical::Zones;

fn run(start: &str, rule: &str) -> Vec<String> {
    let zones = Test::new();
    let cal = parse(&ics(&event(start, &format!("RRULE:{rule}\r\n"))));
    let found = expand(&cal, &zones, ALL);
    assert!(found.skipped.is_empty(), "{:?}", found.skipped);
    dates(&found.instances, zones.zone("US/Old").unwrap())
}

const NINE: &str = ";TZID=US/Old:19970902T090000";

#[test]
fn daily_for_ten_occurrences() {
    let got = run(NINE, "FREQ=DAILY;COUNT=10");
    let want: Vec<String> = (2..=11).map(|d| format!("1997-09-{d:02}")).collect();
    assert_eq!(got, want);
}

#[test]
fn every_other_week_on_tuesday_and_thursday() {
    let got = run(NINE, "FREQ=WEEKLY;INTERVAL=2;COUNT=8;WKST=SU;BYDAY=TU,TH");
    assert_eq!(
        got,
        [
            "1997-09-02",
            "1997-09-04",
            "1997-09-16",
            "1997-09-18",
            "1997-09-30",
            "1997-10-02",
            "1997-10-14",
            "1997-10-16"
        ]
    );
}

#[test]
fn weekly_until_a_utc_moment() {
    let got = run(
        NINE,
        "FREQ=WEEKLY;UNTIL=19971007T000000Z;WKST=SU;BYDAY=TU,TH",
    );
    assert_eq!(
        got,
        [
            "1997-09-02",
            "1997-09-04",
            "1997-09-09",
            "1997-09-11",
            "1997-09-16",
            "1997-09-18",
            "1997-09-23",
            "1997-09-25",
            "1997-09-30",
            "1997-10-02"
        ]
    );
}

#[test]
fn monthly_on_the_first_friday() {
    let got = run(
        ";TZID=US/Old:19970905T090000",
        "FREQ=MONTHLY;COUNT=10;BYDAY=1FR",
    );
    assert_eq!(
        got,
        [
            "1997-09-05",
            "1997-10-03",
            "1997-11-07",
            "1997-12-05",
            "1998-01-02",
            "1998-02-06",
            "1998-03-06",
            "1998-04-03",
            "1998-05-01",
            "1998-06-05"
        ]
    );
}

#[test]
fn monthly_on_the_second_to_last_monday() {
    let got = run(NINE, "FREQ=MONTHLY;COUNT=6;BYDAY=-2MO");
    assert_eq!(
        got,
        [
            "1997-09-22",
            "1997-10-20",
            "1997-11-17",
            "1997-12-22",
            "1998-01-19",
            "1998-02-16"
        ]
    );
}

#[test]
fn monthly_on_the_31st_skips_the_short_months() {
    let got = run(
        ";TZID=US/Old:19970131T090000",
        "FREQ=MONTHLY;COUNT=7;BYMONTHDAY=31",
    );
    assert_eq!(
        got,
        [
            "1997-01-31",
            "1997-03-31",
            "1997-05-31",
            "1997-07-31",
            "1997-08-31",
            "1997-10-31",
            "1997-12-31"
        ]
    );
}

#[test]
fn yearly_in_june_and_july() {
    let got = run(
        ";TZID=US/Old:19970610T090000",
        "FREQ=YEARLY;COUNT=10;BYMONTH=6,7",
    );
    assert_eq!(
        got,
        [
            "1997-06-10",
            "1997-07-10",
            "1998-06-10",
            "1998-07-10",
            "1999-06-10",
            "1999-07-10",
            "2000-06-10",
            "2000-07-10",
            "2001-06-10",
            "2001-07-10"
        ]
    );
}

#[test]
fn every_four_years_the_first_tuesday_after_a_monday_in_november() {
    let got = run(
        ";TZID=US/Old:19961105T090000",
        "FREQ=YEARLY;INTERVAL=4;COUNT=3;BYMONTH=11;BYDAY=TU;BYMONTHDAY=2,3,4,5,6,7,8",
    );
    assert_eq!(got, ["1996-11-05", "2000-11-07", "2004-11-02"]);
}

#[test]
fn the_third_of_tuesday_wednesday_thursday_in_a_month() {
    let got = run(
        ";TZID=US/Old:19970904T090000",
        "FREQ=MONTHLY;COUNT=3;BYDAY=TU,WE,TH;BYSETPOS=3",
    );
    assert_eq!(got, ["1997-09-04", "1997-10-07", "1997-11-06"]);
}

#[test]
fn the_last_working_day_of_the_month() {
    let got = run(
        ";TZID=US/Old:19970929T090000",
        "FREQ=MONTHLY;COUNT=4;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1",
    );
    assert_eq!(
        got,
        ["1997-09-30", "1997-10-31", "1997-11-28", "1997-12-31"]
    );
}

#[test]
fn a_leap_day_comes_every_fourth_year() {
    let got = run(";TZID=US/Old:20240229T090000", "FREQ=YEARLY;COUNT=3");
    assert_eq!(got, ["2024-02-29", "2028-02-29", "2032-02-29"]);
}

#[test]
fn the_wall_clock_holds_across_the_end_of_daylight_saving_time() {
    // 1997-10-26 is when US clocks went back: 09:00 is 13:00Z before, 14:00Z after.
    let zones = Test::new();
    let cal = parse(&ics(&event(
        ";TZID=US/Old:19971024T090000",
        "RRULE:FREQ=DAILY;COUNT=4\r\n",
    )));
    let found = expand(&cal, &zones, ALL).instances;
    let starts: Vec<i64> = found.iter().map(|n| n.start).collect();
    assert_eq!(
        starts,
        [
            utc(1997, 10, 24, 13, 0),
            utc(1997, 10, 25, 13, 0),
            utc(1997, 10, 26, 14, 0),
            utc(1997, 10, 27, 14, 0)
        ]
    );
}

#[test]
fn a_time_in_the_spring_forward_gap_moves_on_by_the_gap() {
    // Berlin, 2024-03-31: 02:00 became 03:00, so 02:30 never came.
    let zones = Test::new();
    let cal = parse(&ics(&event(
        ";TZID=Europe/Berlin:20240330T023000",
        "RRULE:FREQ=DAILY;COUNT=3\r\n",
    )));
    let starts: Vec<i64> = expand(&cal, &zones, ALL)
        .instances
        .iter()
        .map(|n| n.start)
        .collect();
    assert_eq!(
        starts,
        [
            utc(2024, 3, 30, 1, 30),     // 02:30 CET
            utc(2024, 3, 31, 1, 30),     // gap: shifted to 03:30 CEST
            utc(2024, 3, 31 + 1, 0, 30), // 02:30 CEST on the 1st
        ]
    );
}

#[test]
fn a_time_that_came_twice_is_the_earlier() {
    // New York, 2024-11-03: 01:30 came as EDT then as EST.
    let zones = Test::new();
    let cal = parse(&ics(&event(";TZID=America/New_York:20241103T013000", "")));
    let starts: Vec<i64> = expand(&cal, &zones, ALL)
        .instances
        .iter()
        .map(|n| n.start)
        .collect();
    assert_eq!(starts, [utc(2024, 11, 3, 5, 30)]);
}
