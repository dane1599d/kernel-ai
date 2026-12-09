//! AIFF and AIFC: files built here, decoded bit-exact.

mod common;

use common::signal;
use common::wav::*;
use kaiaudio::{Error, Format, Limits, decode};

fn aiff_file(ch: u16, size: u16, rate: f64, s: &[i32], aifc: Option<&[u8; 4]>) -> Vec<u8> {
    let little = aifc == Some(b"sowt");
    let data = aiff_bytes(s, size, little);
    let frames = (s.len() / usize::from(ch)) as u32;
    aiff(
        &[
            chunk(b"COMM", &comm(ch, frames, size, ext80(rate), aifc), true),
            chunk(b"SSND", &ssnd(0, &data), true),
        ],
        aifc.is_some(),
    )
}

#[test]
fn pcm_at_every_size() {
    for size in [1u16, 8, 12, 16, 20, 24, 32] {
        for ch in [1u16, 2, 5] {
            let s = signal(500, usize::from(ch), u32::from(size.max(2)));
            let s: Vec<i32> = if size == 1 {
                s.iter().map(|v| -(v & 1)).collect()
            } else {
                s
            };
            let bytes = aiff_file(ch, size, 44_100.0, &s, None);
            let a = decode(&bytes, &Limits::default()).unwrap_or_else(|e| panic!("{size}: {e}"));
            assert_eq!(a.format, Format::Aiff);
            assert_eq!((a.channels, a.rate, u16::from(a.bits)), (ch, 44_100, size));
            assert!(a.samples == s, "size {size}, {ch} ch");
            assert_eq!(a.channel_mask, None);
        }
    }
}

#[test]
fn aifc_none_sowt_and_fl32() {
    let s = signal(300, 2, 16);
    for name in [b"NONE", b"twos"] {
        let a = decode(
            &aiff_file(2, 16, 48_000.0, &s, Some(name)),
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(
            (a.format, a.samples.as_slice()),
            (Format::Aiff, s.as_slice())
        );
    }
    // sowt: the same samples, little-endian, at 16 and 24 bits.
    let a = decode(
        &aiff_file(2, 16, 48_000.0, &s, Some(b"sowt")),
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(a.samples, s);
    let s24 = signal(300, 2, 24);
    let a = decode(
        &aiff_file(2, 24, 96_000.0, &s24, Some(b"sowt")),
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(a.samples, s24);
    // fl32.
    let xs = [0.5f32, -0.5, 1.0, -1.0, f32::NAN, 4.0];
    let data: Vec<u8> = xs.iter().flat_map(|x| x.to_bits().to_be_bytes()).collect();
    for name in [b"fl32", b"FL32"] {
        let bytes = aiff(
            &[
                chunk(b"COMM", &comm(2, 3, 32, ext80(44_100.0), Some(name)), true),
                chunk(b"SSND", &ssnd(0, &data), true),
            ],
            true,
        );
        let a = decode(&bytes, &Limits::default()).unwrap();
        assert_eq!(a.bits, 32);
        assert_eq!(
            a.samples,
            [1 << 30, -(1 << 30), i32::MAX, i32::MIN, 0, i32::MAX]
        );
    }
}

#[test]
fn the_extended_rate_is_exact_for_every_common_rate() {
    for rate in [
        8_000u32, 11_025, 22_050, 32_000, 44_100, 48_000, 88_200, 96_000, 176_400, 192_000, 1,
    ] {
        let l = Limits {
            max_rate: 192_000,
            ..Limits::default()
        };
        let a = decode(&aiff_file(1, 16, f64::from(rate), &[1, 2], None), &l).unwrap();
        assert_eq!(a.rate, rate);
    }
}

#[test]
fn tags_and_the_ssnd_offset() {
    let s = signal(40, 1, 16);
    let data = aiff_bytes(&s, 16, false);
    let bytes = aiff(
        &[
            chunk(b"NAME", b"Nom de plume", true),
            chunk(b"AUTH", b"An Author", true),
            chunk(b"(c) ", b"2026 Someone", true),
            chunk(b"ANNO", b"a note", true),
            chunk(b"COMM", &comm(1, 40, 16, ext80(44_100.0), None), true),
            // 6 bytes to skip before the samples.
            chunk(b"SSND", &ssnd(6, &data), true),
            chunk(b"MARK", &[0, 0], true),
        ],
        false,
    );
    let a = decode(&bytes, &Limits::default()).unwrap();
    assert_eq!(a.samples, s);
    assert_eq!(a.tag("title"), Some("Nom de plume"));
    assert_eq!(a.tag("artist"), Some("An Author"));
    assert_eq!(a.tag("copyright"), Some("2026 Someone"));
    assert_eq!(a.tag("comment"), Some("a note"));
    // Chunks in the other order.
    let swapped = aiff(
        &[
            chunk(b"SSND", &ssnd(0, &data), true),
            chunk(b"COMM", &comm(1, 40, 16, ext80(44_100.0), None), true),
        ],
        false,
    );
    assert_eq!(decode(&swapped, &Limits::default()).unwrap().samples, s);
}

#[test]
fn the_odd_pad_and_empty_files() {
    // 8-bit mono, 3 frames: an odd SSND body (8 + 3) with its pad byte.
    let s = [-128, 0, 127];
    let a = decode(&aiff_file(1, 8, 8_000.0, &s, None), &Limits::default()).unwrap();
    assert_eq!(a.samples, s);
    let empty = decode(&aiff_file(2, 16, 8_000.0, &[], None), &Limits::default()).unwrap();
    assert_eq!((empty.frames(), empty.samples.len()), (0, 0));
    // Limits.
    let big = aiff_file(2, 16, 48_000.0, &signal(100, 2, 16), None);
    let l = Limits {
        max_samples: 199,
        ..Limits::default()
    };
    assert_eq!(
        decode(&big, &l).unwrap_err(),
        Error::TooBig("total samples")
    );
    let l = Limits {
        max_rate: 47_999,
        ..Limits::default()
    };
    assert_eq!(decode(&big, &l).unwrap_err(), Error::TooBig("sample rate"));
    let l = Limits {
        max_channels: 1,
        ..Limits::default()
    };
    assert_eq!(decode(&big, &l).unwrap_err(), Error::TooBig("channels"));
}

#[test]
fn text_is_utf8_else_mac_roman() {
    let s = signal(4, 1, 16);
    let data = aiff_bytes(&s, 16, false);
    let file = |name: &[u8], auth: &[u8]| {
        aiff(
            &[
                chunk(b"NAME", name, true),
                chunk(b"AUTH", auth, true),
                chunk(b"COMM", &comm(1, 4, 16, ext80(44_100.0), None), true),
                chunk(b"SSND", &ssnd(0, &data), true),
            ],
            false,
        )
    };
    // 0x8E is e-acute in Mac Roman, 0xA5 a bullet, 0xC9 an ellipsis.
    let a = decode(
        &file(b"Caf\x8e \xa5 b\xc9", "Caf\u{e9}".as_bytes()),
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(a.tag("TITLE"), Some("Caf\u{e9} \u{2022} b\u{2026}"));
    assert_eq!(a.tag("ARTIST"), Some("Caf\u{e9}"));
    // The expanded text is capped: a bullet is 3 bytes as UTF-8.
    let tight = Limits {
        max_tag_bytes: 8,
        ..Limits::default()
    };
    let a = decode(&file(&[0xA5; 4], b"ok"), &tight).unwrap();
    assert_eq!((a.tag("TITLE"), a.tag("ARTIST")), (None, Some("ok")));
}
