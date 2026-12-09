//! ReplayGain and R128 tags to a factor.

use kaiaudio::gain::*;
use kaiaudio::{Audio, Format, Tag};

fn rg<'a>(tags: &'a [(&'a str, &'a str)]) -> ReplayGain {
    ReplayGain::from_tags(tags.iter().copied())
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9 * b.abs().max(1.0)
}

fn db(g: Option<Db>) -> Option<f64> {
    g.map(|d| d.db)
}

#[test]
fn the_four_tags_as_players_write_them() {
    let r = rg(&[
        ("REPLAYGAIN_TRACK_GAIN", "-6.50 dB"),
        ("REPLAYGAIN_TRACK_PEAK", "0.988"),
        ("REPLAYGAIN_ALBUM_GAIN", "-7.25 dB"),
        ("REPLAYGAIN_ALBUM_PEAK", "1.012345"),
    ]);
    assert_eq!(db(r.track_gain), Some(-6.5));
    assert_eq!(r.track_peak, Some(0.988));
    assert_eq!(db(r.album_gain), Some(-7.25));
    assert_eq!(r.album_peak, Some(1.012345));
    assert!(r.r128_track.is_none() && r.r128_album.is_none());
    let a = r.factor(&Settings::default());
    assert!(near(a.factor, 10f64.powf(-6.5 / 20.0)), "{}", a.factor);
    assert!(near(a.db, -6.5));
    assert_eq!(a.source, Source::TrackGain);
    assert!(!a.clamped && !a.limited_by_peak);
    let album = r.factor(&Settings {
        mode: Mode::Album,
        ..Settings::default()
    });
    assert_eq!(album.source, Source::AlbumGain);
    assert!(near(album.db, -7.25));
}

#[test]
fn key_case_first_good_tag_and_the_forms_of_a_gain() {
    let r = rg(&[
        ("replaygain_track_gain", "+3.2"),
        ("ReplayGain_Track_Peak", " 0.5 "),
    ]);
    assert_eq!((db(r.track_gain), r.track_peak), (Some(3.2), Some(0.5)));
    // The first that reads wins; a bad one before it does not.
    let r = rg(&[
        ("REPLAYGAIN_TRACK_GAIN", "loud"),
        ("REPLAYGAIN_TRACK_GAIN", "-2 dB"),
        ("REPLAYGAIN_TRACK_GAIN", "-9 dB"),
    ]);
    assert_eq!(db(r.track_gain), Some(-2.0));
    for (text, want) in [
        ("-6.50 dB", -6.5),
        ("-6.50dB", -6.5),
        ("-6.50 DB", -6.5),
        ("  0.5db  ", 0.5),
        ("+0.00 dB", 0.0),
        ("-0.00 dB", 0.0),
        ("12", 12.0),
        ("-12", -12.0),
        ("0", 0.0),
        ("-6.5\tdB", -6.5),
        ("000.5", 0.5),
    ] {
        let g = gain_of(text);
        assert_eq!(g, Some(want), "{text:?}");
    }
}

fn gain_of(text: &str) -> Option<f64> {
    db(rg(&[("REPLAYGAIN_TRACK_GAIN", text)]).track_gain)
}

#[test]
fn what_is_not_a_gain_is_no_tag() {
    for bad in [
        "+inf dB", "-inf dB", "inf", "nan", "NaN dB", "-6,50 dB", "1e2", "1e-2 dB", "- 6", "--6",
        "-+6", "6 dB dB", "6 dBx", "dB", "", " ", "-", "+", ".5", "5.", "-.5 dB", "0x10", "٣",
        "６", "6 7", "6;", "six", "−6 dB", "6.5.5", "1_000", "∞",
    ] {
        assert_eq!(gain_of(bad), None, "{bad:?}");
    }
    // A value of 1 KB (a cap), and one just over 64 bytes, are ignored unread.
    assert_eq!(gain_of(&format!("1{}", "0".repeat(1023))), None);
    assert_eq!(gain_of(&format!("{}1", " ".repeat(70))), None);
    assert_eq!(gain_of(&format!("-{}", "0".repeat(MAX_VALUE_LEN))), None);
    // At the cap it is read.
    assert_eq!(
        gain_of(&format!("{}1", "0".repeat(MAX_VALUE_LEN - 1))),
        Some(1.0)
    );
    // A bad one does not stop the others.
    let r = rg(&[
        ("REPLAYGAIN_TRACK_GAIN", "nan"),
        ("REPLAYGAIN_ALBUM_GAIN", "-3 dB"),
    ]);
    assert_eq!((db(r.track_gain), db(r.album_gain)), (None, Some(-3.0)));
}

#[test]
fn a_gain_past_the_range_is_clamped_and_says_so() {
    let r = rg(&[("REPLAYGAIN_TRACK_GAIN", "+60 dB")]);
    assert_eq!(
        r.track_gain,
        Some(Db {
            db: MAX_GAIN_DB,
            clamped: true
        })
    );
    let a = r.factor(&Settings {
        prevent_clipping: false,
        ..Settings::default()
    });
    assert!(near(a.db, 24.0) && a.clamped);
    assert!(near(a.factor, 10f64.powf(1.2)));
    let r = rg(&[("REPLAYGAIN_TRACK_GAIN", "-100 dB")]);
    assert_eq!(
        r.track_gain,
        Some(Db {
            db: MIN_GAIN_DB,
            clamped: true
        })
    );
    // The range itself is not clamped.
    let r = rg(&[
        ("REPLAYGAIN_TRACK_GAIN", "24"),
        ("REPLAYGAIN_ALBUM_GAIN", "-60"),
    ]);
    assert!(!r.track_gain.unwrap().clamped && !r.album_gain.unwrap().clamped);
    // A number too big for any float is a clamp, not a failure to read.
    let huge = "9".repeat(60);
    assert_eq!(gain_of(&huge), Some(24.0));
    assert_eq!(gain_of(&format!("-{huge}")), Some(-60.0));
}

#[test]
fn a_peak_above_zero_or_none() {
    let p = |t: &str| rg(&[("REPLAYGAIN_TRACK_PEAK", t)]).track_peak;
    assert_eq!(p("0.988"), Some(0.988));
    assert_eq!(p("1"), Some(1.0));
    assert_eq!(p("1.5"), Some(1.5));
    assert_eq!(p("0.000001"), Some(0.000001));
    for bad in [
        "0", "0.0", "0.000", "-0.5", "-1", "nan", "inf", "1e5", "+0.5", "", "x", "0,988", "1 dB",
        ".5",
    ] {
        assert_eq!(p(bad), None, "{bad:?}");
    }
    assert_eq!(p(&"1".repeat(1024)), None);
}

#[test]
fn r128_in_q7_8_moved_to_the_replaygain_reference() {
    let g = |t: &str| db(rg(&[("R128_TRACK_GAIN", t)]).r128_track);
    // -3584 is -14 dB below -23 LUFS: -9 dB at ReplayGain's -18.
    assert_eq!(g("-3584"), Some(-9.0));
    assert_eq!(g("0"), Some(5.0));
    assert_eq!(g("256"), Some(6.0));
    assert_eq!(g("+256"), Some(6.0));
    assert_eq!(g(" -1280 "), Some(0.0));
    assert_eq!(g("-1"), Some(5.0 - 1.0 / 256.0));
    assert_eq!(g("32767").map(|v| v.round()), Some(24.0), "clamped");
    assert!(
        rg(&[("R128_ALBUM_GAIN", "32767")])
            .r128_album
            .unwrap()
            .clamped
    );
    assert_eq!(g("-32768"), Some(MIN_GAIN_DB));
    for bad in [
        "40000",
        "-40000",
        "32768",
        "-32769",
        "1.5",
        "1e3",
        "",
        "-",
        "+",
        "--1",
        "nan",
        "-6.5 dB",
        "٣",
        "99999999999999999999",
    ] {
        assert_eq!(g(bad), None, "{bad:?}");
    }
    assert_eq!(g(&"1".repeat(1024)), None);
    // Through the factor: no peak, so nothing to limit.
    let r = rg(&[("R128_TRACK_GAIN", "256")]);
    let a = r.factor(&Settings::default());
    assert_eq!((a.source, a.limited_by_peak), (Source::TrackR128, false));
    assert!(near(a.db, 6.0));
}

#[test]
fn both_replaygain_and_r128_replaygain_wins_per_scope() {
    let r = rg(&[
        ("R128_TRACK_GAIN", "0"),
        ("REPLAYGAIN_TRACK_GAIN", "-4 dB"),
        ("R128_ALBUM_GAIN", "-256"),
    ]);
    let t = r.factor(&Settings::default());
    assert_eq!((t.source, t.db.round()), (Source::TrackGain, -4.0));
    // Album has only R128.
    let a = r.factor(&Settings {
        mode: Mode::Album,
        ..Settings::default()
    });
    assert_eq!(a.source, Source::AlbumR128);
    assert!(near(a.db, 4.0));
    // An unreadable ReplayGain gain leaves R128 as the only one.
    let r = rg(&[
        ("REPLAYGAIN_TRACK_GAIN", "nan"),
        ("R128_TRACK_GAIN", "-256"),
    ]);
    assert_eq!(r.factor(&Settings::default()).source, Source::TrackR128);
    // The peak is the ReplayGain one's, not R128's (it has none).
    let r = rg(&[
        ("REPLAYGAIN_TRACK_GAIN", "+6 dB"),
        ("REPLAYGAIN_TRACK_PEAK", "0.9"),
        ("R128_TRACK_GAIN", "0"),
    ]);
    let a = r.factor(&Settings::default());
    assert!(a.limited_by_peak && a.source == Source::TrackGain);
}

#[test]
fn track_or_album_with_a_fallback() {
    let only_album = rg(&[("REPLAYGAIN_ALBUM_GAIN", "-5 dB")]);
    let s = Settings::default();
    let a = only_album.factor(&s);
    assert_eq!((a.source, a.db.round()), (Source::AlbumGain, -5.0));
    let no_fallback = Settings {
        fallback: false,
        ..s
    };
    let a = only_album.factor(&no_fallback);
    assert_eq!((a.source, a.factor), (Source::None, 1.0));
    let only_track = rg(&[("REPLAYGAIN_TRACK_GAIN", "-5 dB")]);
    let album_mode = Settings {
        mode: Mode::Album,
        ..s
    };
    assert_eq!(only_track.factor(&album_mode).source, Source::TrackGain);
    assert_eq!(
        only_track
            .factor(&Settings {
                fallback: false,
                ..album_mode
            })
            .source,
        Source::None
    );
    // Nothing at all.
    let none = rg(&[]);
    let a = none.factor(&s);
    assert_eq!(
        (a.source, a.factor, a.db, a.clamped, a.limited_by_peak),
        (Source::None, 1.0, 0.0, false, false)
    );
}

#[test]
fn preamp_untagged_gain_and_clipping() {
    let r = rg(&[
        ("REPLAYGAIN_TRACK_GAIN", "-6 dB"),
        ("REPLAYGAIN_TRACK_PEAK", "0.5"),
    ]);
    let s = Settings {
        preamp_db: 3.0,
        prevent_clipping: false,
        ..Settings::default()
    };
    assert!(near(r.factor(&s).db, -3.0));
    // The preamp is held to 15 dB either way, and a NaN or infinite one is 0.
    assert!(near(
        r.factor(&Settings {
            preamp_db: 100.0,
            ..s
        })
        .db,
        9.0
    ));
    assert!(near(
        r.factor(&Settings {
            preamp_db: -100.0,
            ..s
        })
        .db,
        -21.0
    ));
    assert!(near(
        r.factor(&Settings {
            preamp_db: f64::NAN,
            ..s
        })
        .db,
        -6.0
    ));
    assert!(near(
        r.factor(&Settings {
            preamp_db: f64::INFINITY,
            ..s
        })
        .db,
        -6.0
    ));
    // An untagged file: the untagged gain, the preamp only if asked.
    let none = rg(&[]);
    let u = Settings {
        preamp_db: 3.0,
        untagged_db: -2.0,
        ..Settings::default()
    };
    assert!(near(none.factor(&u).db, -2.0));
    assert!(near(
        none.factor(&Settings {
            preamp_untagged: true,
            ..u
        })
        .db,
        1.0
    ));
    assert!(near(
        none.factor(&Settings {
            untagged_db: f64::NAN,
            ..u
        })
        .db,
        0.0
    ));
    assert!(near(
        none.factor(&Settings {
            untagged_db: 500.0,
            ..u
        })
        .db,
        24.0
    ));
    // Clipping: +6 dB on a peak of 0.9 would pass full scale.
    let loud = rg(&[
        ("REPLAYGAIN_TRACK_GAIN", "+6 dB"),
        ("REPLAYGAIN_TRACK_PEAK", "0.9"),
    ]);
    let a = loud.factor(&Settings::default());
    assert!(a.limited_by_peak && near(a.factor, 1.0 / 0.9), "{a:?}");
    assert!(a.db < 6.0 && a.db > 0.0);
    let off = loud.factor(&Settings {
        prevent_clipping: false,
        ..Settings::default()
    });
    assert!(!off.limited_by_peak && near(off.db, 6.0));
    // A peak that leaves room is no limit; a peak of exactly 1 at 0 dB neither.
    let quiet = rg(&[
        ("REPLAYGAIN_TRACK_GAIN", "+6 dB"),
        ("REPLAYGAIN_TRACK_PEAK", "0.4"),
    ]);
    assert!(!quiet.factor(&Settings::default()).limited_by_peak);
    let unity = rg(&[
        ("REPLAYGAIN_TRACK_GAIN", "0 dB"),
        ("REPLAYGAIN_TRACK_PEAK", "1.0"),
    ]);
    assert!(!unity.factor(&Settings::default()).limited_by_peak);
    // A peak above 1 pulls a quiet gain down as well.
    let hot = rg(&[
        ("REPLAYGAIN_TRACK_GAIN", "0 dB"),
        ("REPLAYGAIN_TRACK_PEAK", "2.0"),
    ]);
    let a = hot.factor(&Settings::default());
    assert!(a.limited_by_peak && near(a.factor, 0.5));
    // The peak of the scope that was used: album mode reads the album peak.
    let both = rg(&[
        ("REPLAYGAIN_TRACK_GAIN", "+6 dB"),
        ("REPLAYGAIN_TRACK_PEAK", "0.9"),
        ("REPLAYGAIN_ALBUM_GAIN", "+6 dB"),
        ("REPLAYGAIN_ALBUM_PEAK", "0.3"),
    ]);
    assert!(
        !both
            .factor(&Settings {
                mode: Mode::Album,
                ..Settings::default()
            })
            .limited_by_peak
    );
    assert!(both.factor(&Settings::default()).limited_by_peak);
}

#[test]
fn from_db_and_apply() {
    assert!(near(from_db(0.0), 1.0));
    assert!(near(from_db(20.0), 10.0));
    assert!(near(from_db(-20.0), 0.1));
    assert!(near(from_db(6.0206), 2.0) || (from_db(6.0206) - 2.0).abs() < 1e-3);
    let mut s = [1000, -1000, 32_767, -32_768, 0];
    apply(&mut s, 16, 2.0);
    assert_eq!(s, [2000, -2000, 32_767, -32_768, 0], "clipped, not wrapped");
    let mut s = [3, -3, 1];
    apply(&mut s, 16, 0.5);
    assert_eq!(s, [2, -2, 1], "rounded to the nearest, half away from zero");
    let mut s = [127, -128, 100];
    apply(&mut s, 8, 1.5);
    assert_eq!(s, [127, -128, 127]);
    let mut s = [i32::MAX, i32::MIN, 1 << 30];
    apply(&mut s, 32, 1.5);
    assert_eq!(s, [i32::MAX, i32::MIN, 1_610_612_736]);
    let mut s = [5, -5];
    apply(&mut s, 16, 0.0);
    assert_eq!(s, [0, 0]);
    // A factor or depth that makes no sense leaves the samples alone.
    for (bits, f) in [
        (16, f64::NAN),
        (16, f64::INFINITY),
        (16, -1.0),
        (0, 1.0),
        (33, 1.0),
        (255, 1.0),
    ] {
        let mut s = [10, -10];
        apply(&mut s, bits, f);
        assert_eq!(s, [10, -10], "{bits} {f}");
    }
    apply(&mut [], 16, 2.0);
}

#[test]
fn from_a_decoded_files_tags() {
    let a = Audio {
        format: Format::Flac,
        channels: 2,
        rate: 44_100,
        bits: 16,
        samples: vec![],
        vendor: None,
        tags: vec![
            Tag {
                key: "REPLAYGAIN_TRACK_GAIN".into(),
                value: "-6.50 dB".into(),
            },
            Tag {
                key: "REPLAYGAIN_TRACK_PEAK".into(),
                value: "0.988".into(),
            },
        ],
        channel_mask: None,
    };
    let r = ReplayGain::from_audio(&a);
    assert_eq!((db(r.track_gain), r.track_peak), (Some(-6.5), Some(0.988)));
    assert_eq!(
        ReplayGain::from_audio(&Audio { tags: vec![], ..a }),
        ReplayGain::default()
    );
}
