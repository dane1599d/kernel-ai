//! WAVE and AIFF files that lie: each is a named error, held to `Limits`, and
//! no cut or flipped byte of a good file panics the decoder (`Error::Codec` is
//! what `decode` turns a panic into, and it must never come back).

mod common;

use common::signal;
use common::wav::*;
use kaiaudio::{Error, Limits, decode};

fn l() -> Limits {
    Limits::default()
}

fn good(big: bool) -> Vec<u8> {
    let f = Fmt::pcm(44_100, 16, 2);
    wave(
        &[
            chunk(b"fmt ", &f.body(big), big),
            info(&[(b"INAM", "t")], big),
            chunk(b"data", &pcm_bytes(&signal(20, 2, 16), 16, big), big),
        ],
        big,
    )
}

fn bad(r: Result<kaiaudio::Audio, Error>) -> String {
    match r {
        Err(Error::Bad(why)) => why,
        other => panic!("not Bad: {:?}", other.map(|a| a.samples.len())),
    }
}

fn set32(v: &mut [u8], at: usize, x: u32, big: bool) {
    v[at..at + 4].copy_from_slice(&if big {
        x.to_be_bytes()
    } else {
        x.to_le_bytes()
    });
}

fn find(v: &[u8], id: &[u8; 4]) -> usize {
    v.windows(4).position(|w| w == id).unwrap()
}

/// The last one: in an RF64 file `ds64`'s table may name a chunk before it.
fn find_last(v: &[u8], id: &[u8; 4]) -> usize {
    v.windows(4).rposition(|w| w == id).unwrap()
}

#[test]
fn sizes_past_the_file_are_truncated() {
    for big in [false, true] {
        let ok = good(big);
        // The form's size.
        let mut v = ok.clone();
        set32(&mut v, 4, ok.len() as u32 - 7, big);
        assert_eq!(decode(&v, &l()).unwrap_err(), Error::Truncated);
        set32(&mut v, 4, u32::MAX, big);
        assert_eq!(decode(&v, &l()).unwrap_err(), Error::Truncated);
        // A chunk's size past the form's end, then past the file's.
        for id in [b"fmt ", b"LIST", b"data"] {
            for size in [1_000_000u32, u32::MAX] {
                let mut v = ok.clone();
                let at = find(&v, id);
                set32(&mut v, at + 4, size, big);
                assert_eq!(
                    decode(&v, &l()).unwrap_err(),
                    Error::Truncated,
                    "{id:?} {size}"
                );
            }
        }
        // A list item past its list.
        let mut v = ok.clone();
        let at = find(&v, b"INAM");
        set32(&mut v, at + 4, 100, big);
        assert_eq!(decode(&v, &l()).unwrap_err(), Error::Truncated);
    }
}

#[test]
fn an_odd_size_without_its_pad_byte_is_not_read_through() {
    // INAM "t\0" is 2 bytes; make a 3-byte chunk first whose pad is missing:
    // the next header starts a byte early, and what it reads is refused.
    let f = Fmt::pcm(8_000, 8, 1);
    let mut v = wave(
        &[
            chunk(b"fmt ", &f.body(false), false),
            chunk(b"odd ", &[1, 2, 3], false),
            chunk(b"data", &[130, 131, 132, 133], false),
        ],
        false,
    );
    let at = find(&v, b"odd ") + 11;
    v.remove(at); // the pad
    let n = v.len() as u32 - 8;
    set32(&mut v, 4, n, false);
    let r = decode(&v, &l());
    assert!(
        matches!(r, Err(Error::Truncated | Error::Bad(_))),
        "{:?}",
        r.map(|a| a.samples)
    );
    // A file that ends after an odd chunk with no pad is fine (see wav.rs).
}

#[test]
fn data_and_fmt_missing_or_twice() {
    let f = Fmt::pcm(8_000, 16, 1);
    let fmt = chunk(b"fmt ", &f.body(false), false);
    let data = chunk(b"data", &[0, 0, 1, 0], false);
    assert!(bad(decode(&wave(std::slice::from_ref(&fmt), false), &l())).contains("no data"));
    assert!(bad(decode(&wave(std::slice::from_ref(&data), false), &l())).contains("no fmt"));
    assert!(bad(decode(&wave(&[], false), &l())).contains("no fmt"));
    assert!(
        bad(decode(
            &wave(&[fmt.clone(), data.clone(), data.clone()], false),
            &l()
        ))
        .contains("two data")
    );
    assert!(
        bad(decode(
            &wave(&[fmt.clone(), fmt.clone(), data.clone()], false),
            &l()
        ))
        .contains("two fmt")
    );
    // A second data chunk of another size, hidden behind a LIST.
    let v = wave(
        &[
            fmt.clone(),
            data.clone(),
            info(&[(b"INAM", "x")], false),
            chunk(b"data", &[], false),
        ],
        false,
    );
    assert!(bad(decode(&v, &l())).contains("two data"));
}

#[test]
fn block_align_channels_and_depth_that_do_not_agree() {
    let data = vec![0u8; 16];
    let go = |f: &Fmt| decode(&wave_of(f, &data, false), &l());
    let mut f = Fmt::pcm(44_100, 16, 2);
    for align in [0u16, 2, 3, 5, 8, 65_535] {
        f.align = Some(align);
        assert!(bad(go(&f)).contains("block align"), "{align}");
    }
    f.align = None;
    f.channels = 0;
    f.align = Some(0);
    assert!(bad(go(&f)).contains("0 channels"));
    f.channels = 9;
    f.align = None;
    assert_eq!(go(&f).unwrap_err(), Error::TooBig("channels"));
    f.channels = u16::MAX;
    f.align = Some(0);
    assert_eq!(go(&f).unwrap_err(), Error::TooBig("channels"));
    // Rate 0, and a rate past the ceiling.
    let f = Fmt::pcm(0, 16, 2);
    assert!(bad(go(&f)).contains("rate of 0"));
    assert_eq!(
        go(&Fmt::pcm(u32::MAX, 16, 2)).unwrap_err(),
        Error::TooBig("sample rate")
    );
    // Data that is not whole frames.
    let f = Fmt::pcm(44_100, 16, 2);
    for n in [1usize, 2, 3, 5, 15] {
        let r = decode(&wave_of(&f, &data[..n], false), &l());
        assert!(bad(r).contains("whole number of frames"), "{n}");
    }
    // Formats that are not PCM or float, and depths that are not 8/16/24/32.
    for (tag, bits) in [
        (2u16, 4u16),
        (6, 8),
        (7, 8),
        (0x55, 0),
        (1, 12),
        (1, 0),
        (1, 64),
        (3, 16),
        (3, 24),
        (0xFFFF, 16),
    ] {
        let f = Fmt {
            tag,
            bits,
            align: Some(2),
            ..Fmt::pcm(8_000, 16, 1)
        };
        assert!(bad(go(&f)).contains("unsupported"), "{tag} {bits}");
    }
}

#[test]
fn extensible_that_contradicts_itself() {
    let data = vec![0u8; 12];
    let go = |f: &Fmt| decode(&wave_of(f, &data, false), &l());
    let mk = |valid, mask, sub| Fmt {
        ext: Some((valid, mask, sub)),
        ..Fmt::pcm(8_000, 16, 2)
    };
    assert!(go(&mk(16, 3, 1)).is_ok());
    assert!(bad(go(&mk(17, 3, 1))).contains("valid bits"));
    assert!(bad(go(&mk(0, 3, 1))).contains("valid bits"));
    assert!(bad(go(&mk(16, 7, 1))).contains("mask"));
    assert!(bad(go(&mk(16, 1, 1))).contains("mask"));
    assert!(bad(go(&mk(16, u32::MAX, 1))).contains("mask"));
    assert!(bad(go(&mk(16, 3, 2))).contains("unsupported"));
    // A foreign GUID, and a body that stops short.
    let mut v = wave_of(&mk(16, 3, 1), &data, false);
    let at = find(&v, b"fmt ") + 8 + 24 + 4;
    v[at] = 1;
    assert!(bad(decode(&v, &l())).contains("subformat"));
    let mut v = wave_of(&mk(16, 3, 1), &data, false);
    let at = find(&v, b"fmt ") + 4;
    set32(&mut v, at, 20, false); // fmt claims 20 bytes: the data chunk's header is inside it
    assert!(decode(&v, &l()).is_err());
    let short = wave(
        &[
            chunk(b"fmt ", &[1, 0, 1, 0], false),
            chunk(b"data", &[], false),
        ],
        false,
    );
    assert!(bad(decode(&short, &l())).contains("fmt"));
}

#[test]
fn rf64_sizes_that_disagree_with_the_chunks() {
    let f = Fmt::pcm(48_000, 16, 2);
    let data = pcm_bytes(&signal(100, 2, 16), 16, false);
    let ok = Rf64 {
        riff: None,
        data: None,
        samples: None,
        table: vec![],
        data_field: u32::MAX,
    };
    let mk = |r: &Rf64| decode(&rf64(&f, &data, r), &l());
    assert!(mk(&ok).is_ok());
    let r = |f: &dyn Fn(&mut Rf64)| {
        let mut r = Rf64 {
            riff: None,
            data: None,
            samples: None,
            table: vec![],
            data_field: u32::MAX,
        };
        f(&mut r);
        r
    };
    // The riff size past the file.
    assert_eq!(
        mk(&r(&|r| r.riff = Some(1 << 40))).unwrap_err(),
        Error::Truncated
    );
    assert_eq!(
        mk(&r(&|r| r.riff = Some(u64::MAX))).unwrap_err(),
        Error::Truncated
    );
    // The data size: past the file; and smaller than the chunk (the rest is
    // then a chunk header cut short, or junk).
    assert_eq!(
        mk(&r(&|r| r.data = Some(1 << 40))).unwrap_err(),
        Error::Truncated
    );
    assert_eq!(
        mk(&r(&|r| r.data = Some(u64::MAX))).unwrap_err(),
        Error::Truncated
    );
    assert!(mk(&r(&|r| r.data = Some(data.len() as u64 - 4))).is_err());
    // A real size field that ds64 contradicts.
    let wrong = r(&|r| {
        r.data_field = data.len() as u32;
        r.data = Some(data.len() as u64 + 4);
    });
    assert!(bad(mk(&wrong)).contains("different sizes"));
    // The sample count against the data.
    for n in [0u64, 99, 101, u64::MAX] {
        assert!(
            bad(mk(&r(&|r| r.samples = Some(n)))).contains("ds64 counts"),
            "{n}"
        );
    }
    // A 0xFFFFFFFF size on a chunk ds64 does not list.
    let mut v = rf64(&f, &data, &ok);
    let at = find_last(&v, b"fmt ") + 4;
    set32(&mut v, at, u32::MAX, false);
    assert!(bad(decode(&v, &l())).contains("ds64 does not give"));
    // And one it lists, with a size past the file.
    let listed = r(&|r| r.table = vec![(*b"fmt ", 1 << 41)]);
    let mut v = rf64(&f, &data, &listed);
    let at = find_last(&v, b"fmt ") + 4;
    set32(&mut v, at, u32::MAX, false);
    assert_eq!(decode(&v, &l()).unwrap_err(), Error::Truncated);
    // A table count the chunk cannot hold.
    let mut v = rf64(&f, &data, &ok);
    set32(&mut v, 12 + 8 + 24, u32::MAX, false);
    assert!(bad(decode(&v, &l())).contains("table"));
    // ds64 not first, missing, too short, or repeated.
    let mut v = rf64(&f, &data, &ok);
    v[12..16].copy_from_slice(b"junk");
    assert!(bad(decode(&v, &l())).contains("not ds64"));
    let mut v = rf64(&f, &data, &ok);
    set32(&mut v, 16, 16, false);
    assert!(decode(&v, &l()).is_err());
    let mut v = rf64(&f, &data, &ok);
    set32(&mut v, 4, 100, false);
    assert!(bad(decode(&v, &l())).contains("0xFFFFFFFF"));
    assert_eq!(
        decode(b"RF64\xff\xff\xff\xffWAVE", &l()).unwrap_err(),
        Error::Bad("an RF64 file's first chunk is not ds64".into())
    );
    // A data size of 2^40 under tight ceilings is refused before any sample.
    let big = r(&|r| {
        r.data = Some(1 << 40);
        r.samples = Some(1 << 38);
        r.riff = Some(1 << 41);
    });
    assert!(mk(&big).is_err());
}

#[test]
fn aiff_rates_that_are_not_rates() {
    let go = |rate: [u8; 10]| {
        decode(
            &aiff(
                &[
                    chunk(b"COMM", &comm(1, 2, 16, rate, None), true),
                    chunk(b"SSND", &ssnd(0, &[0, 1, 0, 2]), true),
                ],
                false,
            ),
            &l(),
        )
    };
    let ext = |se: u16, mant: u64| {
        let mut b = [0u8; 10];
        b[..2].copy_from_slice(&se.to_be_bytes());
        b[2..].copy_from_slice(&mant.to_be_bytes());
        b
    };
    assert!(bad(go([0; 10])).contains("rate of 0"));
    assert!(bad(go(ext(0x7FFF, 1 << 63))).contains("infinite"));
    assert!(bad(go(ext(0x7FFF, 0))).contains("infinite"));
    assert!(bad(go(ext(0xFFFF, u64::MAX))).contains("infinite"));
    assert!(bad(go(ext(0xC00E, 0xAC44 << 48))).contains("negative"));
    assert!(bad(go(ext(0x400E, (44_100u64 << 48) | 1))).contains("whole"));
    assert!(bad(go(ext(0x3FFE, 1 << 63))).contains("below 1 Hz"));
    assert!(bad(go(ext(0x0000, 1))).contains("below 1 Hz"));
    assert!(bad(go(ext(0x0000, u64::MAX))).contains("below 1 Hz"));
    assert!(bad(go(ext(0x3FFF - 70, 1 << 63))).contains("below 1 Hz"));
    for se in [0x401F, 0x4020, 0x7FFE, 0x4100, 0x4040] {
        assert_eq!(
            go(ext(se, 1 << 63)).unwrap_err(),
            Error::TooBig("sample rate"),
            "{se:x}"
        );
        // Every mantissa bit set is a whole number only from 2^63 up.
        if se >= 0x403F {
            assert_eq!(
                go(ext(se, u64::MAX)).unwrap_err(),
                Error::TooBig("sample rate"),
                "{se:x}"
            );
        }
    }
    // 192001 Hz; a mantissa that is not normalised but is a rate.
    assert_eq!(go(ext(0x400E, 0xAC44 << 48)).unwrap().rate, 44_100);
    assert_eq!(go(ext(0x400E + 1, 0x5622 << 48)).unwrap().rate, 44_100);
    assert_eq!(
        go(ext(0x400E, 0xAC44 << 48)).map(|a| a.samples),
        Ok(vec![1, 2])
    );
    assert_eq!(
        go(ext(0x4010 - 1 + 2, 0x8000 << 48)).unwrap_err(),
        Error::TooBig("sample rate")
    );
    let l1 = Limits {
        max_rate: 44_099,
        ..l()
    };
    let r = decode(
        &aiff(
            &[
                chunk(
                    b"COMM",
                    &comm(1, 0, 16, ext(0x400E, 0xAC44 << 48), None),
                    true,
                ),
                chunk(b"SSND", &ssnd(0, &[]), true),
            ],
            false,
        ),
        &l1,
    );
    assert_eq!(r.unwrap_err(), Error::TooBig("sample rate"));
}

#[test]
fn aiff_structure_that_lies() {
    let s = aiff_bytes(&signal(10, 2, 16), 16, false);
    let comm_ok = comm(2, 10, 16, ext80(44_100.0), None);
    let with = |c: Vec<u8>, ss: Vec<u8>| {
        aiff(
            &[chunk(b"COMM", &c, true), chunk(b"SSND", &ss, true)],
            false,
        )
    };
    assert!(decode(&with(comm_ok.clone(), ssnd(0, &s)), &l()).is_ok());
    // Frames claimed against the data held.
    let r = decode(
        &with(comm(2, 11, 16, ext80(44_100.0), None), ssnd(0, &s)),
        &l(),
    );
    assert_eq!(r.unwrap_err(), Error::Truncated);
    let r = decode(
        &with(comm(2, 9, 16, ext80(44_100.0), None), ssnd(0, &s)),
        &l(),
    );
    assert!(bad(r).contains("COMM counts 9"));
    // A frame count only a file of gigabytes could hold, with a small file, and
    // with the sample ceiling raised out of the way.
    let huge = comm(8, u32::MAX, 32, ext80(44_100.0), None);
    assert_eq!(
        decode(&with(huge.clone(), ssnd(0, &s)), &l()).unwrap_err(),
        Error::TooBig("total samples")
    );
    let open = Limits {
        max_samples: u64::MAX,
        ..l()
    };
    assert_eq!(
        decode(&with(huge, ssnd(0, &s)), &open).unwrap_err(),
        Error::Truncated
    );
    // Sizes, channels, offsets.
    for size in [0u16, 33, 64, u16::MAX] {
        let r = decode(
            &with(comm(2, 10, size, ext80(44_100.0), None), ssnd(0, &s)),
            &l(),
        );
        assert!(bad(r).contains("sample size"), "{size}");
    }
    let r = decode(
        &with(comm(0, 10, 16, ext80(44_100.0), None), ssnd(0, &s)),
        &l(),
    );
    assert!(bad(r).contains("0 channels"));
    let r = decode(
        &with(comm(9, 10, 16, ext80(44_100.0), None), ssnd(0, &s)),
        &l(),
    );
    assert_eq!(r.unwrap_err(), Error::TooBig("channels"));
    let mut off = ssnd(0, &s);
    off[..4].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(bad(decode(&with(comm_ok.clone(), off), &l())).contains("offset"));
    assert!(bad(decode(&with(comm_ok.clone(), vec![0; 7]), &l())).contains("SSND"));
    assert!(bad(decode(&with(vec![0; 17], ssnd(0, &s)), &l())).contains("COMM"));
    // Missing and doubled chunks.
    let c = chunk(b"COMM", &comm_ok, true);
    let d = chunk(b"SSND", &ssnd(0, &s), true);
    assert!(bad(decode(&aiff(std::slice::from_ref(&c), false), &l())).contains("no SSND"));
    assert!(bad(decode(&aiff(std::slice::from_ref(&d), false), &l())).contains("no COMM"));
    assert!(
        bad(decode(
            &aiff(&[c.clone(), d.clone(), d.clone()], false),
            &l()
        ))
        .contains("two SSND")
    );
    assert!(
        bad(decode(
            &aiff(&[c.clone(), c.clone(), d.clone()], false),
            &l()
        ))
        .contains("two COMM")
    );
    // AIFC: unknown compression, fl32 at the wrong size, a short COMM.
    for name in [b"ima4", b"ulaw", b"alaw", b"MAC3", b"\0\0\0\0"] {
        let r = decode(
            &with(comm(2, 10, 16, ext80(44_100.0), Some(name)), ssnd(0, &s))
                .iter()
                .enumerate()
                .map(|(i, b)| if i == 11 { b'C' } else { *b })
                .collect::<Vec<u8>>(),
            &l(),
        );
        assert!(bad(r).contains("unsupported"), "{name:?}");
    }
    let fl = aiff(
        &[
            chunk(
                b"COMM",
                &comm(2, 5, 16, ext80(44_100.0), Some(b"fl32")),
                true,
            ),
            chunk(b"SSND", &ssnd(0, &s), true),
        ],
        true,
    );
    assert!(bad(decode(&fl, &l())).contains("fl32"));
    let short = aiff(
        &[
            chunk(b"COMM", &comm_ok, true),
            chunk(b"SSND", &ssnd(0, &s), true),
        ],
        true,
    );
    assert!(bad(decode(&short, &l())).contains("COMM"));
    // Sizes past the file.
    let ok = with(comm_ok, ssnd(0, &s));
    for size in [1_000_000u32, u32::MAX] {
        let mut v = ok.clone();
        let at = find(&v, b"SSND") + 4;
        set32(&mut v, at, size, true);
        assert_eq!(decode(&v, &l()).unwrap_err(), Error::Truncated);
        let mut v = ok.clone();
        set32(&mut v, 4, size, true);
        assert_eq!(decode(&v, &l()).unwrap_err(), Error::Truncated);
    }
}

#[test]
fn other_riffs_and_forms_are_unsupported() {
    assert_eq!(
        decode(b"RIFF\x04\0\0\0AVI ", &l()).unwrap_err(),
        Error::Unsupported
    );
    assert_eq!(
        decode(b"RIFF\x04\0\0\0WEBP", &l()).unwrap_err(),
        Error::Unsupported
    );
    assert_eq!(
        decode(b"FORM\0\0\0\x04ILBM", &l()).unwrap_err(),
        Error::Unsupported
    );
    assert_eq!(
        decode(b"FORM\0\0\0\x04", &l()).unwrap_err(),
        Error::Truncated
    );
    assert_eq!(decode(b"RIFF", &l()).unwrap_err(), Error::Truncated);
    assert_eq!(decode(b"FORM", &l()).unwrap_err(), Error::Truncated);
    assert_eq!(decode(b"RF64", &l()).unwrap_err(), Error::Truncated);
}

fn never_codec(name: &str, bytes: &[u8]) {
    // Every cut is refused.
    for cut in 0..bytes.len() {
        let r = decode(&bytes[..cut], &l());
        assert!(r.is_err(), "{name} cut at {cut} of {} decoded", bytes.len());
        assert_ne!(r.unwrap_err(), Error::Codec, "{name} cut at {cut}");
    }
    // Every byte set to a few values: an answer, never a panic.
    for at in 0..bytes.len() {
        for v in [0x00u8, 0x01, 0x7F, 0x80, 0xFF] {
            let mut m = bytes.to_vec();
            m[at] = v;
            if let Err(e) = decode(&m, &l()) {
                assert_ne!(e, Error::Codec, "{name}: byte {at} = {v:#x}");
            }
        }
    }
}

#[test]
fn no_cut_or_flipped_byte_panics() {
    never_codec("wav", &good(false));
    never_codec("rifx", &good(true));
    let mut f = Fmt::pcm(48_000, 24, 6);
    f.ext = Some((24, 0x3F, 1));
    never_codec(
        "extensible",
        &wave_of(&f, &pcm_bytes(&signal(4, 6, 24), 24, false), false),
    );
    let r = Rf64 {
        riff: None,
        data: None,
        samples: None,
        table: vec![(*b"LIST", 8)],
        data_field: u32::MAX,
    };
    never_codec(
        "rf64",
        &rf64(
            &Fmt::pcm(8_000, 16, 1),
            &pcm_bytes(&signal(6, 1, 16), 16, false),
            &r,
        ),
    );
    let s = aiff_bytes(&signal(6, 2, 16), 16, false);
    for aifc in [None, Some(b"NONE"), Some(b"sowt")] {
        let v = aiff(
            &[
                chunk(b"NAME", b"n", true),
                chunk(b"COMM", &comm(2, 6, 16, ext80(44_100.0), aifc), true),
                chunk(b"SSND", &ssnd(2, &s), true),
            ],
            aifc.is_some(),
        );
        never_codec("aiff", &v);
    }
}
