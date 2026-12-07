mod common;
use common::{T0, date};
use webnet::date::parse;

/// RFC 9110 5.6.7: the three formats, one instant.
#[test]
fn the_three_formats_of_the_rfcs_example_are_one_instant() {
    assert_eq!(parse("Sun, 06 Nov 1994 08:49:37 GMT", 0), Some(T0));
    assert_eq!(parse("Sunday, 06-Nov-94 08:49:37 GMT", T0), Some(T0));
    assert_eq!(parse("Sun Nov  6 08:49:37 1994", 0), Some(T0));
    assert_eq!(date(T0), "Sun, 06 Nov 1994 08:49:37 GMT");
}

#[test]
fn a_two_digit_year_is_the_nearest_century_not_over_fifty_years_ahead() {
    // 2026-12-05 12:00:00 UTC.
    let now = 1_796_472_000;
    let y = |yy: &str| parse(&format!("Monday, 01-Jan-{yy} 00:00:00 GMT"), now).unwrap();
    assert_eq!(y("70"), 3_155_760_000);
    assert!(y("76") > now && y("77") < now);
    assert_eq!(y("26") / 31_556_952, 56);
}

#[test]
fn dates_that_are_not_dates_are_none() {
    for bad in [
        "",
        "0",
        "tomorrow",
        "Sun, 06 Nov 1994 08:49:37 UTC",
        "Sun, 06 Nov 1994 08:49:37",
        "Sun, 6 Nov 1994 08:49:37 GMT",
        "Sun, 06 Nov 94 08:49:37 GMT",
        "Sun, 31 Apr 1994 08:49:37 GMT",
        "Sun, 29 Feb 1995 08:49:37 GMT",
        "Sun, 06 Nov 1994 24:49:37 GMT",
        "Sun, 06 Nov 1994 08:60:37 GMT",
        "Sun, 06 Nov 1969 23:59:59 GMT",
        "Sun, 06 Foo 1994 08:49:37 GMT",
        "Xyz, 06 Nov 1994 08:49:37 GMT",
        "Sun Nov  6 08:49:37",
        "Sun, 06 Nov 1994 08:49:37 GMT garbage",
        "Sun, +6 Nov 1994 08:49:37 GMT",
        "Sun, 06 Nov 1994 -8:49:37 GMT",
    ] {
        assert_eq!(parse(bad, T0), None, "{bad:?}");
    }
    assert!(parse("Thu, 29 Feb 1996 08:49:37 GMT", 0).is_some());
    assert_eq!(parse(&"a".repeat(100_000), 0), None);
    assert_eq!(parse("Sun, 06 Nov 1994 08:49:37 GMT \u{e9}", 0), None);
}

#[test]
fn the_epoch_and_the_last_year_are_dates() {
    assert_eq!(parse("Thu, 01 Jan 1970 00:00:00 GMT", 0), Some(0));
    assert!(parse("Fri, 31 Dec 9999 23:59:59 GMT", 0).is_some());
    assert_eq!(parse("Thu, 01 Jan 10000 00:00:00 GMT", 0), None);
}
