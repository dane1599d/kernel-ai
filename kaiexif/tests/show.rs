//! The info panel's strings.

use kaiexif::show::*;
use kaiexif::{DateTime, Exif, Gps, Rational};

fn r(num: u32, den: u32) -> Rational {
    Rational { num, den }
}

fn dt() -> DateTime {
    DateTime {
        year: 2024,
        month: 3,
        day: 10,
        hour: 14,
        minute: 5,
        second: 9,
    }
}

#[test]
fn exposure_times() {
    for (n, d, want) in [
        (1, 250, "1/250 s"),
        (1, 8000, "1/8000 s"),
        (1, 2, "1/2 s"),
        (1, 3, "1/3 s"),
        (1, 4, "1/4 s"),
        (10, 2500, "1/250 s"),
        (13, 100, "1/8 s"),
        (2, 5, "0.4 s"),
        (3, 10, "0.3 s"),
        (3, 4, "0.75 s"),
        (1, 1, "1 s"),
        (3, 2, "1.5 s"),
        (5, 2, "2.5 s"),
        (30, 1, "30 s"),
        (60, 2, "30 s"),
        (13, 10, "1.3 s"),
        (0, 1, "0 s"),
        (0, 5, "0 s"),
        (1, u32::MAX, "1/4294967295 s"),
        (u32::MAX, 1, "4294967295 s"),
        (u32::MAX, u32::MAX, "1 s"),
        (u32::MAX - 1, u32::MAX, "0.999 s"),
        (1, 3000, "1/3000 s"),
        (333, 1000, "1/3 s"),
        (334, 1000, "1/3 s"),
        (999, 1000, "0.999 s"),
        (9999, 10000, "0.999 s"),
        (995, 1000, "0.995 s"),
        (66, 100, "0.66 s"),
        (2, 3, "0.67 s"),
    ] {
        assert_eq!(exposure_time(r(n, d)).as_deref(), Some(want), "{n}/{d}");
    }
    // A zero denominator is no string at all.
    for n in [0, 1, 30, u32::MAX] {
        assert_eq!(exposure_time(r(n, 0)), None);
    }
}

#[test]
fn aperture_focal_length_and_iso() {
    assert_eq!(f_number(r(28, 10)).as_deref(), Some("f/2.8"));
    assert_eq!(f_number(r(8, 1)).as_deref(), Some("f/8"));
    assert_eq!(f_number(r(14, 10)).as_deref(), Some("f/1.4"));
    assert_eq!(f_number(r(95, 100)).as_deref(), Some("f/0.95"));
    assert_eq!(f_number(r(7, 10)).as_deref(), Some("f/0.7"));
    assert_eq!(f_number(r(1, 1)).as_deref(), Some("f/1"));
    assert_eq!(f_number(r(22, 1)).as_deref(), Some("f/22"));
    assert_eq!(f_number(r(5, 3)).as_deref(), Some("f/1.7"));
    assert_eq!(f_number(r(0, 1)), None);
    assert_eq!(f_number(r(28, 0)), None);
    assert_eq!(focal_length(r(35, 1), None).as_deref(), Some("35 mm"));
    assert_eq!(focal_length(r(42, 10), None).as_deref(), Some("4.2 mm"));
    assert_eq!(
        focal_length(r(42, 10), Some(26)).as_deref(),
        Some("4.2 mm (26 mm equivalent)")
    );
    assert_eq!(
        focal_length(r(35, 1), Some(36)).as_deref(),
        Some("35 mm (36 mm equivalent)")
    );
    assert_eq!(
        focal_length(r(35, 1), Some(0)).as_deref(),
        Some("35 mm"),
        "a 35 mm equivalent of 0 is none"
    );
    assert_eq!(
        focal_length(r(50, 1), Some(50)).as_deref(),
        Some("50 mm"),
        "the same as the focal length adds nothing"
    );
    assert_eq!(focal_length(r(35, 0), Some(50)), None);
    assert_eq!(focal_length(r(0, 1), Some(50)), None);
    assert_eq!(iso(400), "ISO 400");
    assert_eq!(iso(0), "ISO 0");
    assert_eq!(iso(u32::MAX), "ISO 4294967295");
}

#[test]
fn the_date_with_its_offset_or_without() {
    assert_eq!(date_time(dt(), Some(60)), "2024-03-10 14:05:09 +01:00");
    assert_eq!(date_time(dt(), Some(-210)), "2024-03-10 14:05:09 -03:30");
    assert_eq!(date_time(dt(), Some(0)), "2024-03-10 14:05:09 +00:00");
    assert_eq!(date_time(dt(), Some(845)), "2024-03-10 14:05:09 +14:05");
    assert_eq!(date_time(dt(), None), "2024-03-10 14:05:09");
    let early = DateTime {
        year: 7,
        month: 1,
        day: 2,
        hour: 0,
        minute: 0,
        second: 0,
    };
    assert_eq!(date_time(early, None), "0007-01-02 00:00:00");
    assert_eq!(offset(i16::MIN), "-546:08");
    assert_eq!(offset(i16::MAX), "+546:07");
}

#[test]
fn gps_in_degrees_minutes_seconds() {
    // London, 51.507222 N and 0.127500 W: 51°30′26″ and 0°7′39″.
    let g = Gps {
        latitude_micro: Some(51_507_222),
        longitude_micro: Some(-127_500),
        altitude_milli: Some(35_000),
    };
    assert_eq!(coordinates(&g).as_deref(), Some("51°30′26″ N, 0°7′39″ W"));
    assert_eq!(
        coordinates_decimal(&g).as_deref(),
        Some("51.507222, -0.127500")
    );
    assert_eq!(altitude(35_000), "35 m");
    // 0 degrees exactly.
    assert_eq!(latitude(0).as_deref(), Some("0°0′0″ N"));
    assert_eq!(longitude(0).as_deref(), Some("0°0′0″ E"));
    let zero = Gps {
        latitude_micro: Some(0),
        longitude_micro: Some(0),
        altitude_milli: Some(0),
    };
    assert_eq!(coordinates(&zero).as_deref(), Some("0°0′0″ N, 0°0′0″ E"));
    assert_eq!(
        coordinates_decimal(&zero).as_deref(),
        Some("0.000000, 0.000000")
    );
    assert_eq!(altitude(0), "0 m");
    // The extremes.
    assert_eq!(latitude(90_000_000).as_deref(), Some("90°0′0″ N"));
    assert_eq!(latitude(-90_000_000).as_deref(), Some("90°0′0″ S"));
    assert_eq!(longitude(180_000_000).as_deref(), Some("180°0′0″ E"));
    assert_eq!(longitude(-180_000_000).as_deref(), Some("180°0′0″ W"));
    assert_eq!(latitude(90_000_001), None);
    assert_eq!(latitude(i32::MAX), None);
    assert_eq!(latitude(i32::MIN), None);
    assert_eq!(longitude(180_000_001), None);
    assert_eq!(longitude(i32::MIN), None);
    let far = Gps {
        latitude_micro: Some(-90_000_000),
        longitude_micro: Some(-180_000_000),
        altitude_milli: None,
    };
    assert_eq!(coordinates(&far).as_deref(), Some("90°0′0″ S, 180°0′0″ W"));
    assert_eq!(
        coordinates_decimal(&far).as_deref(),
        Some("-90.000000, -180.000000")
    );
    // Out of range or incomplete: nothing.
    for (lat, lon) in [
        (Some(91_000_000), Some(0)),
        (Some(0), Some(181_000_000)),
        (Some(i32::MAX), Some(i32::MIN)),
        (Some(0), None),
        (None, Some(0)),
        (None, None),
    ] {
        let g = Gps {
            latitude_micro: lat,
            longitude_micro: lon,
            altitude_milli: None,
        };
        assert_eq!(coordinates(&g), None, "{lat:?} {lon:?}");
        assert_eq!(coordinates_decimal(&g), None, "{lat:?} {lon:?}");
    }
}

#[test]
fn seconds_round_and_carry() {
    // 59.5 seconds rounds up into the minute, a minute into the degree.
    assert_eq!(latitude(10_016_527).as_deref(), Some("10°0′59″ N"));
    assert_eq!(
        latitude(10_016_667).as_deref(),
        Some("10°1′0″ N"),
        "60″ is a minute"
    );
    assert_eq!(
        latitude(9_999_999).as_deref(),
        Some("10°0′0″ N"),
        "and 60′ a degree"
    );
    assert_eq!(latitude(89_999_999).as_deref(), Some("90°0′0″ N"));
    assert_eq!(latitude(1).as_deref(), Some("0°0′0″ N"));
    assert_eq!(
        latitude(-1).as_deref(),
        Some("0°0′0″ N"),
        "zero is N or E, from either side"
    );
    assert_eq!(longitude(-1).as_deref(), Some("0°0′0″ E"));
    assert_eq!(longitude(-138).as_deref(), Some("0°0′0″ E"));
    assert_eq!(latitude(-138).as_deref(), Some("0°0′0″ N"));
    assert_eq!(latitude(-139).as_deref(), Some("0°0′1″ S"));
    assert_eq!(latitude(1_000_000).as_deref(), Some("1°0′0″ N"));
    assert_eq!(latitude(500_000).as_deref(), Some("0°30′0″ N"));
    assert_eq!(longitude(-7_000_000).as_deref(), Some("7°0′0″ W"));
    // Every minute of a degree reads as itself.
    for m in 0..60u32 {
        let micro = (m * 1_000_000 / 60) as i32 + 1;
        let s = latitude(micro).unwrap();
        assert!(
            s.starts_with(&format!("0°{m}′")) || s.starts_with(&format!("0°{}′", m + 1)),
            "{micro} {s}"
        );
    }
}

#[test]
fn altitude_in_metres() {
    assert_eq!(altitude(120_000), "120 m");
    assert_eq!(altitude(120_449), "120.4 m");
    assert_eq!(altitude(120_450), "120.5 m");
    assert_eq!(altitude(-12_500), "-12.5 m");
    assert_eq!(altitude(-12_000), "-12 m");
    assert_eq!(altitude(-1), "0 m", "a millimetre below is not a sign");
    assert_eq!(altitude(-49), "0 m");
    assert_eq!(altitude(-50), "-0.1 m");
    assert_eq!(altitude(-499), "-0.5 m");
    assert_eq!(altitude(8_848_860), "8848.9 m");
    assert_eq!(altitude(-10_994_000), "-10994 m");
    assert_eq!(altitude(i64::MAX), "9223372036854775.8 m");
    assert_eq!(altitude(i64::MIN), "-9223372036854775.8 m");
}

#[test]
fn camera_and_size() {
    assert_eq!(
        camera(Some("Canon"), Some("EOS R5")).as_deref(),
        Some("Canon EOS R5")
    );
    assert_eq!(
        camera(Some("Canon"), Some("Canon EOS R5")).as_deref(),
        Some("Canon EOS R5")
    );
    assert_eq!(
        camera(Some("CANON"), Some("Canon EOS R5")).as_deref(),
        Some("Canon EOS R5")
    );
    assert_eq!(
        camera(Some("Canon"), Some("Canonet")).as_deref(),
        Some("Canon Canonet"),
        "a word boundary, not a prefix"
    );
    assert_eq!(
        camera(Some("NIKON CORPORATION"), Some("NIKON D850")).as_deref(),
        Some("NIKON D850")
    );
    assert_eq!(
        camera(Some("OLYMPUS IMAGING CORP."), Some("OLYMPUS E-M1")).as_deref(),
        Some("OLYMPUS E-M1")
    );
    assert_eq!(
        camera(Some("Canon"), Some("Canon")).as_deref(),
        Some("Canon")
    );
    assert_eq!(
        camera(Some("Canon"), Some("Canon-EOS")).as_deref(),
        Some("Canon-EOS")
    );
    assert_eq!(
        camera(Some("RICOH IMAGING COMPANY, LTD."), Some("PENTAX K-1")).as_deref(),
        Some("RICOH IMAGING COMPANY, LTD. PENTAX K-1")
    );
    assert_eq!(camera(Some("Nikon"), None).as_deref(), Some("Nikon"));
    assert_eq!(camera(None, Some("X100V")).as_deref(), Some("X100V"));
    assert_eq!(camera(Some(" "), Some("")), None);
    assert_eq!(camera(None, None), None);
    // A model that ends part way through a character of the make is no panic.
    assert_eq!(camera(Some("日本"), Some("日")).as_deref(), Some("日本 日"));
    assert_eq!(camera(Some("é"), Some("e")).as_deref(), Some("é e"));
    assert_eq!(dimensions(4032, 3024), "4032 × 3024");
    assert_eq!(dimensions(0, u32::MAX), "0 × 4294967295");
}

#[test]
fn the_panel_lists_what_there_is_in_order() {
    let mut e = Exif::default();
    assert!(panel(&e, None).is_empty());
    e.make = Some("Canon".into());
    e.model = Some("Canon EOS R5".into());
    e.date_time_original = Some(dt());
    e.offset_minutes = Some(-300);
    e.pixel_x = Some(8192);
    e.pixel_y = Some(5464);
    e.exposure.time = Some(r(1, 250));
    e.exposure.f_number = Some(r(28, 10));
    e.exposure.iso = Some(400);
    e.exposure.focal_length = Some(r(35, 1));
    e.gps = Some(Gps {
        latitude_micro: Some(51_507_222),
        longitude_micro: Some(-127_500),
        altitude_milli: Some(-12_500),
    });
    let rows: Vec<(&str, String)> = panel(&e, Some(35))
        .into_iter()
        .map(|r| (r.label, r.value))
        .collect();
    let want = [
        ("Camera", "Canon EOS R5"),
        ("Taken", "2024-03-10 14:05:09 -05:00"),
        ("Size", "8192 × 5464"),
        ("Exposure", "1/250 s"),
        ("Aperture", "f/2.8"),
        ("ISO", "ISO 400"),
        ("Focal length", "35 mm"),
        ("Location", "51°30′26″ N, 0°7′39″ W"),
        ("Coordinates", "51.507222, -0.127500"),
        ("Altitude", "-12.5 m"),
    ];
    assert_eq!(rows.len(), want.len());
    for (got, want) in rows.iter().zip(want) {
        assert_eq!((got.0, got.1.as_str()), want);
    }
    // No offset: the date is shown without one. No GPS: no location rows.
    e.offset_minutes = None;
    e.gps = None;
    e.exposure.time = Some(r(1, 0));
    let rows = panel(&e, None);
    assert_eq!(
        rows.iter().find(|r| r.label == "Taken").unwrap().value,
        "2024-03-10 14:05:09"
    );
    assert!(
        rows.iter()
            .all(|r| r.label != "Exposure" && r.label != "Location" && r.label != "Altitude")
    );
    assert_eq!(
        rows.iter()
            .find(|r| r.label == "Focal length")
            .unwrap()
            .value,
        "35 mm"
    );
    // GPS with only an altitude shows only that.
    e.gps = Some(Gps {
        altitude_milli: Some(1_000),
        ..Gps::default()
    });
    let rows = panel(&e, None);
    assert_eq!(
        rows.last().map(|r| (r.label, r.value.as_str())),
        Some(("Altitude", "1 m"))
    );
    assert!(
        rows.iter()
            .all(|r| r.label != "Location" && r.label != "Coordinates")
    );
}
