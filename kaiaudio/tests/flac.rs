//! FLAC: bit-exact against the PCM the clip was made from, at the depths and
//! channel assignments the writer in `common` can make.

mod common;

use common::*;
use kaiaudio::{Error, Format, Limits, decode};

fn roundtrip(f: &Flac, frames: usize) {
    let pcm = signal(frames, f.channels, f.bits);
    let bytes = f.encode(&pcm);
    let a = decode(&bytes, &Limits::default()).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(a.format, Format::Flac);
    assert_eq!(a.channels as usize, f.channels);
    assert_eq!(a.rate, f.rate);
    assert_eq!(a.bits as u32, f.bits);
    assert_eq!(a.frames(), frames as u64);
    assert!(
        a.samples == pcm,
        "samples differ ({} frames, {} bits)",
        frames,
        f.bits
    );
}

#[test]
fn every_subframe_kind_is_exact() {
    let mut f = Flac::new(44_100, 16, 1);
    f.subs = vec![
        Sub::Verbatim,
        Sub::Constant,
        Sub::Fixed(0),
        Sub::Fixed(1),
        Sub::Fixed(2),
        Sub::Fixed(3),
        Sub::Fixed(4),
    ];
    f.block = 576;
    // Many frames, so each kind turns up, and a short last frame.
    roundtrip(&f, 576 * 14 + 100);
}

#[test]
fn constant_subframes_hold_a_constant_column() {
    let mut f = Flac::new(8_000, 16, 2);
    f.subs = vec![Sub::Constant];
    let pcm = vec![-1234i32; 2 * 4096];
    let a = decode(&f.encode(&pcm), &Limits::default()).unwrap();
    assert_eq!(a.samples, pcm);
}

#[test]
fn stereo_assignments_are_exact() {
    for assign in [
        Assign::Independent,
        Assign::LeftSide,
        Assign::SideRight,
        Assign::MidSide,
    ] {
        for bits in [16, 24] {
            let mut f = Flac::new(48_000, bits, 2);
            f.assign = assign;
            f.subs = vec![Sub::Fixed(2), Sub::Fixed(1), Sub::Verbatim];
            f.block = 1000;
            roundtrip(&f, 5200);
        }
    }
}

#[test]
fn depths_and_channel_counts() {
    for (bits, channels) in [(8, 1), (12, 2), (16, 6), (20, 1), (24, 8)] {
        let mut f = Flac::new(96_000, bits, channels);
        f.subs = vec![Sub::Fixed(3), Sub::Verbatim];
        f.block = 700;
        roundtrip(&f, 2100);
    }
}

#[test]
fn tags_and_duration() {
    let mut f = Flac::new(44_100, 16, 2);
    f.tags = vec![
        ("Title".into(), "Kai".into()),
        ("artist".into(), "Someone".into()),
        ("TITLE".into(), "again".into()),
    ];
    let pcm = signal(44_100 * 3 + 441, 2, 16);
    let a = decode(&f.encode(&pcm), &Limits::default()).unwrap();
    assert_eq!(a.vendor.as_deref(), Some("kaiaudio-test"));
    assert_eq!(a.tag("title"), Some("Kai"));
    assert_eq!(a.tag("ARTIST"), Some("Someone"));
    assert_eq!(a.tags.len(), 3);
    assert_eq!(a.tags[1].key, "ARTIST");
    assert_eq!(a.frames(), 44_100 * 3 + 441);
    assert_eq!(a.duration().as_millis(), 3010);
}

#[test]
fn an_unknown_total_is_counted_from_the_frames() {
    let mut f = Flac::new(44_100, 16, 1);
    f.declared = 0;
    let pcm = signal(5000, 1, 16);
    let a = decode(&f.encode(&pcm), &Limits::default()).unwrap();
    assert_eq!(a.samples, pcm);
}

#[test]
fn the_ceilings_refuse() {
    let mut f = Flac::new(44_100, 16, 2);
    f.block = 1152;
    let pcm = signal(4000, 2, 16);
    let bytes = f.encode(&pcm);
    let tight = |l: Limits| decode(&bytes, &l).unwrap_err();
    let d = Limits::default();
    assert_eq!(
        tight(Limits {
            max_channels: 1,
            ..d
        }),
        Error::TooBig("channels")
    );
    assert_eq!(
        tight(Limits {
            max_rate: 44_099,
            ..d
        }),
        Error::TooBig("sample rate")
    );
    assert_eq!(
        tight(Limits {
            max_frame: 1151,
            ..d
        }),
        Error::TooBig("frame size")
    );
    assert_eq!(
        tight(Limits {
            max_samples: 7999,
            ..d
        }),
        Error::TooBig("total samples")
    );
    assert_eq!(
        tight(Limits {
            max_bytes: bytes.len() - 1,
            ..d
        }),
        Error::TooBig("file bytes")
    );
    // The same, with no total declared: caught as the frames decode.
    let mut g = Flac::new(44_100, 16, 2);
    g.declared = 0;
    let bytes = g.encode(&pcm);
    assert_eq!(
        decode(
            &bytes,
            &Limits {
                max_samples: 7999,
                ..d
            }
        )
        .unwrap_err(),
        Error::TooBig("total samples")
    );
    assert!(
        decode(
            &bytes,
            &Limits {
                max_samples: 8000,
                ..d
            }
        )
        .is_ok()
    );
}

#[test]
fn tag_ceilings_drop_tags_not_the_file() {
    let mut f = Flac::new(44_100, 16, 1);
    f.tags = (0..10)
        .map(|i| (format!("K{i}"), "v".repeat(100)))
        .collect();
    let bytes = f.encode(&signal(100, 1, 16));
    let l = Limits {
        max_tags: 3,
        ..Limits::default()
    };
    assert_eq!(decode(&bytes, &l).unwrap().tags.len(), 3);
    let l = Limits {
        max_tag_bytes: 50,
        ..Limits::default()
    };
    assert!(decode(&bytes, &l).unwrap().tags.is_empty());
}
