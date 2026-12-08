//! WAVE: files built here, decoded bit-exact.

mod common;

use common::signal;
use common::wav::*;
use kaiaudio::{Format, Limits, decode};

fn pcm(rate: u32, bits: u16, channels: u16, big: bool, frames: usize) {
    let s = signal(frames, usize::from(channels), u32::from(bits));
    // 8-bit WAVE is unsigned in the file and signed in the result.
    let want: Vec<i32> = s.clone();
    let bytes = wave_of(
        &Fmt::pcm(rate, bits, channels),
        &pcm_bytes(&s, bits, big),
        big,
    );
    let a = decode(&bytes, &Limits::default()).unwrap_or_else(|e| panic!("{bits} {big}: {e}"));
    assert_eq!(a.format, Format::Wav);
    assert_eq!(
        (a.channels, a.rate, u16::from(a.bits)),
        (channels, rate, bits)
    );
    assert_eq!(a.frames(), frames as u64);
    assert!(a.samples == want, "{bits} bits, big {big}, {channels} ch");
    assert_eq!(a.channel_mask, None);
}

#[test]
fn pcm_at_every_depth_both_byte_orders() {
    for big in [false, true] {
        for bits in [8, 16, 24, 32] {
            for ch in [1, 2, 6] {
                pcm(44_100, bits, ch, big, 700);
            }
        }
    }
    pcm(8_000, 16, 1, false, 0);
    pcm(192_000, 24, 2, false, 1);
}

#[test]
fn extremes_and_the_pad_byte() {
    // 8-bit mono, odd length: the data chunk gets a pad byte inside the form.
    let s = [-128, 127, 0, 5, -5];
    let bytes = wave_of(&Fmt::pcm(8000, 8, 1), &pcm_bytes(&s, 8, false), false);
    assert_eq!(decode(&bytes, &Limits::default()).unwrap().samples, s);
    // And a last odd chunk with no pad byte, as some writers leave it.
    let mut cut = bytes.clone();
    cut.pop();
    let n = cut.len() as u32 - 8;
    cut[4..8].copy_from_slice(&n.to_le_bytes());
    assert_eq!(decode(&cut, &Limits::default()).unwrap().samples, s);
}

#[test]
fn float_is_scaled_to_32_bits() {
    let xs = [
        0.0f32,
        0.5,
        -0.5,
        1.0,
        -1.0,
        0.25,
        2.0,
        -3.0,
        f32::NAN,
        f32::INFINITY,
        1.0 / 1_048_576.0,
    ];
    for big in [false, true] {
        let bytes = wave_of(&Fmt::float(48_000, 32, 1), &f32_bytes(&xs, big), big);
        let a = decode(&bytes, &Limits::default()).unwrap();
        assert_eq!(a.bits, 32);
        assert_eq!(
            a.samples,
            [
                0,
                1 << 30,
                -(1 << 30),
                i32::MAX,
                i32::MIN,
                1 << 29,
                i32::MAX,
                i32::MIN,
                0,
                i32::MAX,
                1 << 11
            ]
        );
    }
    let ys = [0.5f64, -0.125, 1e300, f64::NEG_INFINITY];
    let bytes = wave_of(&Fmt::float(48_000, 64, 2), &f64_bytes(&ys, false), false);
    assert_eq!(
        decode(&bytes, &Limits::default()).unwrap().samples,
        [1 << 30, -(1 << 28), i32::MAX, i32::MIN]
    );
}

#[test]
fn extensible_gives_the_channel_mask_and_the_subformat() {
    let s = signal(300, 6, 24);
    // 5.1: FL FR FC LFE BL BR.
    let mut f = Fmt::pcm(48_000, 24, 6);
    f.ext = Some((24, 0x3F, 1));
    let bytes = wave_of(&f, &pcm_bytes(&s, 24, false), false);
    let a = decode(&bytes, &Limits::default()).unwrap();
    assert_eq!(a.channel_mask, Some(0x3F));
    assert_eq!(a.samples, s);
    // Valid bits below the container: left-justified in the file, shifted down
    // and reported as the valid depth.
    let mut g = Fmt::pcm(44_100, 24, 2);
    g.ext = Some((20, 3, 1));
    let s2 = signal(100, 2, 24);
    let a = decode(
        &wave_of(&g, &pcm_bytes(&s2, 24, false), false),
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(a.bits, 20);
    assert_eq!(a.samples, s2.iter().map(|v| v >> 4).collect::<Vec<_>>());
    // Valid bits of 0 are the container's.
    let mut z = Fmt::pcm(44_100, 24, 2);
    z.ext = Some((0, 3, 1));
    let a = decode(
        &wave_of(&z, &pcm_bytes(&s2, 24, false), false),
        &Limits::default(),
    )
    .unwrap();
    assert_eq!((a.bits, a.samples), (24, s2.clone()));
    // Float subformat, a zero mask (no mask), and big-endian.
    let mut h = Fmt::float(48_000, 32, 1);
    h.ext = Some((32, 0, 3));
    for big in [false, true] {
        let a = decode(
            &wave_of(&h, &f32_bytes(&[0.5, -0.5], big), big),
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(
            (a.channel_mask, a.samples),
            (None, vec![1 << 30, -(1 << 30)])
        );
    }
}

#[test]
fn list_info_gives_tags_and_vendor() {
    let f = Fmt::pcm(44_100, 16, 1);
    let bytes = wave(
        &[
            chunk(b"fmt ", &f.body(false), false),
            info(
                &[
                    (b"INAM", "A Title"),
                    (b"IART", "Someone"),
                    (b"IPRD", "The Album"),
                    (b"ICRD", "2026-12-08"),
                    (b"ISFT", "kai-test 1.0"),
                    (b"IXYZ", "odd one"),
                ],
                false,
            ),
            chunk(b"junk", &[1, 2, 3], false),
            chunk(b"data", &pcm_bytes(&[1, 2, 3], 16, false), false),
        ],
        false,
    );
    let a = decode(&bytes, &Limits::default()).unwrap();
    assert_eq!(a.tag("title"), Some("A Title"));
    assert_eq!(a.tag("ARTIST"), Some("Someone"));
    assert_eq!(a.tag("album"), Some("The Album"));
    assert_eq!(a.tag("date"), Some("2026-12-08"));
    assert_eq!(a.tag("IXYZ"), Some("odd one"));
    assert_eq!(a.vendor.as_deref(), Some("kai-test 1.0"));
    assert_eq!(a.samples, [1, 2, 3]);
    // The tag ceilings apply.
    let few = Limits {
        max_tags: 2,
        ..Limits::default()
    };
    assert_eq!(decode(&bytes, &few).unwrap().tags.len(), 2);
    let short = Limits {
        max_tag_bytes: 12,
        ..Limits::default()
    };
    let t = decode(&bytes, &short).unwrap();
    assert!(t.tag("title").is_some() && t.tag("album").is_none());
    // Big-endian too.
    let b = wave(
        &[
            chunk(b"fmt ", &f.body(true), true),
            info(&[(b"INAM", "Z")], true),
            chunk(b"data", &pcm_bytes(&[7], 16, true), true),
        ],
        true,
    );
    assert_eq!(
        decode(&b, &Limits::default()).unwrap().tag("TITLE"),
        Some("Z")
    );
}

#[test]
fn chunks_in_any_order_and_unknown_ones_skipped() {
    let f = Fmt::pcm(22_050, 16, 2);
    let s = signal(50, 2, 16);
    let data = chunk(b"data", &pcm_bytes(&s, 16, false), false);
    let fmt = chunk(b"fmt ", &f.body(false), false);
    let fact = chunk(b"fact", &50u32.to_le_bytes(), false);
    for order in [
        [&fmt, &data, &fact],
        [&data, &fmt, &fact],
        [&fact, &data, &fmt],
    ] {
        let chunks: Vec<Vec<u8>> = order.iter().map(|c| (*c).clone()).collect();
        let a = decode(&wave(&chunks, false), &Limits::default()).unwrap();
        assert_eq!(a.samples, s);
    }
    // Trailing bytes after the form are not part of it.
    let mut v = wave(&[fmt.clone(), data.clone()], false);
    v.extend_from_slice(b"trailing junk");
    assert_eq!(decode(&v, &Limits::default()).unwrap().samples, s);
}

#[test]
fn rf64_with_its_sizes_in_ds64() {
    let f = Fmt::pcm(96_000, 24, 2);
    let s = signal(1000, 2, 24);
    let data = pcm_bytes(&s, 24, false);
    let r = Rf64 {
        riff: None,
        data: None,
        samples: None,
        table: vec![],
        data_field: u32::MAX,
    };
    let a = decode(&rf64(&f, &data, &r), &Limits::default()).unwrap();
    assert_eq!(
        (a.format, a.samples.as_slice()),
        (Format::Wav, s.as_slice())
    );
    // A real size in the data chunk that agrees is fine too.
    let r = Rf64 {
        data_field: data.len() as u32,
        ..r
    };
    assert_eq!(
        decode(&rf64(&f, &data, &r), &Limits::default())
            .unwrap()
            .samples,
        s
    );
}

#[test]
fn duration_and_limits_apply() {
    let bytes = wave_of(
        &Fmt::pcm(8_000, 16, 1),
        &pcm_bytes(&signal(4_000, 1, 16), 16, false),
        false,
    );
    let a = decode(&bytes, &Limits::default()).unwrap();
    assert_eq!(a.duration().as_millis(), 500);
    let l = Limits {
        max_samples: 3_999,
        ..Limits::default()
    };
    assert_eq!(
        decode(&bytes, &l).unwrap_err(),
        kaiaudio::Error::TooBig("total samples")
    );
    let l = Limits {
        max_rate: 7_999,
        ..Limits::default()
    };
    assert_eq!(
        decode(&bytes, &l).unwrap_err(),
        kaiaudio::Error::TooBig("sample rate")
    );
    let l = Limits {
        max_bytes: bytes.len() - 1,
        ..Limits::default()
    };
    assert_eq!(
        decode(&bytes, &l).unwrap_err(),
        kaiaudio::Error::TooBig("file bytes")
    );
    let st = wave_of(
        &Fmt::pcm(8_000, 16, 2),
        &pcm_bytes(&signal(4, 2, 16), 16, false),
        false,
    );
    let l = Limits {
        max_channels: 1,
        ..Limits::default()
    };
    assert_eq!(
        decode(&st, &l).unwrap_err(),
        kaiaudio::Error::TooBig("channels")
    );
}

#[test]
fn a_damaged_info_list_keeps_the_tags_before_the_damage() {
    let f = Fmt::pcm(44_100, 16, 1);
    for big in [false, true] {
        let mut body = b"INFO".to_vec();
        body.extend(chunk(b"INAM", b"kept\0", big));
        // A header whose size runs past the list, then more that is never read.
        body.extend_from_slice(b"IART");
        body.extend_from_slice(&if big {
            1000u32.to_be_bytes()
        } else {
            1000u32.to_le_bytes()
        });
        body.extend(chunk(b"IPRD", b"lost\0", big));
        let v = wave(
            &[
                chunk(b"fmt ", &f.body(big), big),
                chunk(b"LIST", &body, big),
                chunk(b"data", &pcm_bytes(&[1, 2], 16, big), big),
            ],
            big,
        );
        let a = decode(&v, &Limits::default()).unwrap();
        assert_eq!(a.samples, [1, 2]);
        assert_eq!(a.tag("TITLE"), Some("kept"));
        assert_eq!((a.tag("ARTIST"), a.tag("ALBUM")), (None, None));
    }
}

#[test]
fn text_is_utf8_else_latin1_and_unknown_ids_are_filtered() {
    let f = Fmt::pcm(44_100, 16, 1);
    let go = |items: &[(&[u8; 4], &[u8])], l: &Limits| {
        let mut body = b"INFO".to_vec();
        for (id, t) in items {
            body.extend(chunk(id, t, false));
        }
        let v = wave(
            &[
                chunk(b"fmt ", &f.body(false), false),
                chunk(b"LIST", &body, false),
                chunk(b"data", &[0, 0], false),
            ],
            false,
        );
        decode(&v, l).unwrap()
    };
    let l = Limits::default();
    let a = go(
        &[
            (b"INAM", b"Caf\xe9 \xfcber\0"),
            (b"IART", "Caf\u{e9}".as_bytes()),
            (b"IPRD", b"trailing   "),
        ],
        &l,
    );
    assert_eq!(a.tag("TITLE"), Some("Caf\u{e9} \u{fc}ber"));
    assert_eq!(a.tag("ARTIST"), Some("Caf\u{e9}"));
    assert_eq!(a.tag("ALBUM"), Some("trailing"));
    // The expanded text is capped: 9 bytes of 0xE9 are 18 as UTF-8, over 16.
    let tight = Limits {
        max_tag_bytes: 16,
        ..Limits::default()
    };
    let a = go(&[(b"INAM", &[0xE9; 9]), (b"IART", &[0xE9; 4])], &tight);
    assert_eq!(
        (a.tag("TITLE"), a.tag("ARTIST")),
        (None, Some("\u{e9}\u{e9}\u{e9}\u{e9}"))
    );
    // `keep_tag` drops a long tag first; the software line (the vendor) skips it,
    // so it sees `text()`'s own cap on the expanded string: eight bytes of 0xE9
    // are 16 as UTF-8 (kept), nine are 18 (dropped).
    let a = go(&[(b"ISFT", &[0xE9; 8])], &tight);
    assert_eq!(a.vendor.as_deref(), Some("\u{e9}".repeat(8).as_str()));
    let a = go(&[(b"ISFT", &[0xE9; 9])], &tight);
    assert_eq!(a.vendor, None);
    // Another id is its own key only if it is printable ASCII without `=`.
    let a = go(
        &[
            (b"IXYZ", b"one"),
            (b"I=XY", b"two"),
            (b"I\0XY", b"three"),
            (b"I\x01XY", b"four"),
            (b"I\xffXY", b"five"),
            (b"I XY", b"six"),
        ],
        &l,
    );
    let keys: Vec<&str> = a.tags.iter().map(|t| t.key.as_str()).collect();
    assert_eq!(keys, ["IXYZ", "I XY"]);
}

#[test]
fn extensible_samples_at_a_narrower_valid_depth_are_right_justified() {
    // 12 valid bits in 16: the file holds them in the top 12.
    let vals = [-2048, 2047, 0, 5, -5];
    let stored: Vec<i32> = vals.iter().map(|v| v << 4).collect();
    let mut f = Fmt::pcm(8_000, 16, 1);
    f.ext = Some((12, 0, 1));
    let a = decode(
        &wave_of(&f, &pcm_bytes(&stored, 16, false), false),
        &Limits::default(),
    )
    .unwrap();
    assert_eq!((a.bits, a.samples), (12, vals.to_vec()));
}

#[test]
fn rf64_with_a_sample_count_of_zero_has_none() {
    let f = Fmt::pcm(48_000, 16, 2);
    let data = pcm_bytes(&signal(10, 2, 16), 16, false);
    let r = Rf64 {
        riff: None,
        data: None,
        samples: Some(0),
        table: vec![],
        data_field: u32::MAX,
    };
    assert_eq!(
        decode(&rf64(&f, &data, &r), &Limits::default())
            .unwrap()
            .frames(),
        10
    );
}
