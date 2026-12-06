//! Truncated, oversized and lying files are refused, never a panic (and for
//! Vorbis, never a lewton allocation that would end the process).

mod common;

use common::*;
use kaiaudio::{Error, Limits, decode};

fn flac(declared: u64, channels: usize) -> (Vec<u8>, Vec<i32>) {
    let mut f = Flac::new(44_100, 16, channels);
    f.subs = vec![Sub::Fixed(2), Sub::Verbatim];
    f.block = 512;
    f.declared = declared;
    f.tags = vec![("TITLE".into(), "t".into())];
    let pcm = signal(2000, channels, 16);
    (f.encode(&pcm), pcm)
}

#[test]
fn nothing_and_other_formats_are_unsupported() {
    let l = Limits::default();
    assert_eq!(decode(b"", &l).unwrap_err(), Error::Unsupported);
    assert_eq!(decode(b"RIFF....WAVE", &l).unwrap_err(), Error::Unsupported);
    assert_eq!(decode(b"ID3\x03\x00", &l).unwrap_err(), Error::Unsupported);
    // Opus in Ogg.
    let head = {
        let mut p = b"OpusHead".to_vec();
        p.extend_from_slice(&[1, 2, 0, 0, 0x80, 0xBB, 0, 0, 0, 0, 0]);
        p
    };
    let bytes = ogg_of(&[head], false);
    assert_eq!(decode(&bytes, &l).unwrap_err(), Error::Unsupported);
}

#[test]
fn every_cut_of_a_flac_is_refused() {
    let (bytes, _) = flac(2000, 2);
    for cut in 0..bytes.len() {
        let r = decode(&bytes[..cut], &Limits::default());
        assert!(r.is_err(), "a FLAC cut at {cut} of {} decoded", bytes.len());
        assert_ne!(
            r.unwrap_err(),
            Error::Codec,
            "the codec panicked on a cut at {cut}"
        );
    }
    assert!(decode(&bytes, &Limits::default()).is_ok());
}

#[test]
fn a_total_that_is_not_what_the_frames_hold_is_refused() {
    let l = Limits::default();
    let (more, _) = flac(2001, 1);
    assert_eq!(decode(&more, &l).unwrap_err(), Error::Truncated);
    let (fewer, _) = flac(1999, 1);
    assert!(matches!(decode(&fewer, &l).unwrap_err(), Error::Bad(_)));
}

#[test]
fn a_header_claiming_a_huge_total_is_refused_before_decoding() {
    let (mut bytes, _) = flac(2000, 2);
    // STREAMINFO's total is 36 bits: the low nibble of the block's byte 13
    // (file byte 21, after "fLaC" and the 4-byte block header) and its bytes
    // 14 to 17. Set them to 2^36 - 1.
    bytes[21] |= 0x0F;
    bytes[22..26].copy_from_slice(&[0xFF; 4]);
    assert_eq!(
        decode(&bytes, &Limits::default()).unwrap_err(),
        Error::TooBig("total samples")
    );
}

#[test]
fn damaged_flacs_never_panic() {
    let (bytes, _) = flac(2000, 2);
    let mut seed = 99u64;
    let mut refused = 0;
    for _ in 0..3000 {
        let mut b = bytes.clone();
        for _ in 0..1 + seed % 4 {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let at = (seed >> 33) as usize % b.len();
            b[at] ^= 1 << ((seed >> 20) % 8);
        }
        seed = seed.wrapping_add(1);
        // Whatever it says, it says it without panicking: the call returning is
        // the test. A frame's CRC makes nearly every flip an error.
        match decode(&b, &Limits::default()) {
            Err(Error::Codec) => panic!("the codec panicked on a damaged FLAC"),
            Err(_) => refused += 1,
            Ok(_) => {}
        }
    }
    assert!(
        refused > 2000,
        "only {refused} of 3000 damaged files were refused"
    );
}

fn vorbis(comment: Vec<u8>, setup: Vec<u8>, ident: Vec<u8>) -> Vec<u8> {
    ogg_of(&[ident, comment, setup], true)
}

fn setup_header(book: &[u8]) -> Vec<u8> {
    let mut p = vec![5];
    p.extend_from_slice(b"vorbis");
    p.push(0); // one codebook
    p.extend_from_slice(book);
    p
}

/// A codebook header as bits, least significant first.
fn codebook(dims: u32, entries: u32, ordered: bool, lookup: u32) -> Vec<u8> {
    let mut bits: Vec<bool> = Vec::new();
    let mut put = |v: u64, n: u32| (0..n).for_each(|i| bits.push((v >> i) & 1 == 1));
    put(0x564342, 24);
    put(u64::from(dims), 16);
    put(u64::from(entries), 24);
    put(u64::from(ordered), 1);
    if ordered {
        put(0, 5);
        put(u64::from(entries), 64 - u64::from(entries).leading_zeros());
    } else {
        put(1, 1); // sparse
        for _ in 0..entries {
            put(0, 1);
        }
    }
    put(u64::from(lookup), 4);
    if lookup != 0 {
        put(0, 32);
        put(0, 32);
        put(3, 4);
        put(0, 1);
        for _ in 0..8 {
            put(0, 8);
        }
    }
    bits.chunks(8)
        .map(|c| {
            c.iter()
                .enumerate()
                .fold(0u8, |a, (i, &b)| a | (u8::from(b) << i))
        })
        .collect()
}

fn ok_ident() -> Vec<u8> {
    vorbis_ident(2, 44_100, 8, 11)
}

fn ok_comment() -> Vec<u8> {
    vorbis_comment(3, b"abc", 0, &[])
}

#[test]
fn a_lying_comment_header_is_refused_not_allocated() {
    let l = Limits::default();
    let setup = setup_header(&codebook(1, 16, false, 0));
    // Vendor length 4 GiB - 1 in a packet of a few bytes.
    let c = vorbis_comment(u32::MAX, b"abc", 0, &[]);
    assert!(matches!(
        decode(&vorbis(c, setup.clone(), ok_ident()), &l).unwrap_err(),
        Error::Bad(_)
    ));
    // 4 Gi comments claimed.
    let c = vorbis_comment(3, b"abc", u32::MAX, &[]);
    assert!(matches!(
        decode(&vorbis(c, setup.clone(), ok_ident()), &l).unwrap_err(),
        Error::Bad(_)
    ));
    // One comment claiming 4 GiB - 1.
    let c = vorbis_comment(3, b"abc", 1, &u32::MAX.to_le_bytes());
    assert!(matches!(
        decode(&vorbis(c, setup, ok_ident()), &l).unwrap_err(),
        Error::Bad(_)
    ));
}

#[test]
fn a_lying_setup_header_is_refused_not_allocated() {
    let l = Limits::default();
    // A one-bit-per-entry codebook claiming 2^20 entries x 65535 dimensions of
    // lookup, in a packet of a few bytes (ordered: runs, not entries, are coded).
    let book = codebook(65_535, 1 << 20, true, 1);
    let r = decode(&vorbis(ok_comment(), setup_header(&book), ok_ident()), &l);
    assert_eq!(r.unwrap_err(), Error::TooBig("Vorbis codebook lookup"));
    // Past the entries ceiling.
    let book = codebook(1, (1 << 20) + 1, true, 0);
    let r = decode(&vorbis(ok_comment(), setup_header(&book), ok_ident()), &l);
    assert_eq!(r.unwrap_err(), Error::TooBig("Vorbis codebook entries"));
    let book = codebook(1, 0xFF_FFFF, true, 0);
    let r = decode(&vorbis(ok_comment(), setup_header(&book), ok_ident()), &l);
    assert_eq!(r.unwrap_err(), Error::TooBig("Vorbis codebook entries"));
    // Entries that the packet has no bits for.
    let book = &codebook(2, 4096, false, 0)[..20];
    let r = decode(&vorbis(ok_comment(), setup_header(book), ok_ident()), &l);
    assert_eq!(r.unwrap_err(), Error::Truncated);
}

#[test]
fn the_vorbis_ceilings_refuse_from_the_ident_header() {
    let l = Limits::default();
    let setup = setup_header(&codebook(1, 16, false, 0));
    let go = |ident| decode(&vorbis(ok_comment(), setup.clone(), ident), &l);
    assert_eq!(
        go(vorbis_ident(9, 44_100, 8, 11)).unwrap_err(),
        Error::TooBig("channels")
    );
    assert_eq!(
        go(vorbis_ident(2, 192_001, 8, 11)).unwrap_err(),
        Error::TooBig("sample rate")
    );
    let small = Limits {
        max_frame: 1024,
        ..l
    };
    let r = decode(&vorbis(ok_comment(), setup, ok_ident()), &small);
    assert_eq!(r.unwrap_err(), Error::TooBig("frame size"));
}

#[test]
fn a_comment_block_whose_count_it_cannot_hold_is_refused() {
    // A VORBIS_COMMENT block whose count its own bytes cannot hold: refused as
    // malformed. (The declared-longer-than-the-file case, which claxon would
    // reserve for, is in tests/alloc.rs.)
    let (flac, _) = flac(2000, 1);
    let mut bytes = flac[..4].to_vec();
    bytes.extend_from_slice(&[0, 0, 0, 34]);
    bytes.extend_from_slice(&flac[8..42]);
    let mut body = Vec::new();
    body.extend_from_slice(&0u32.to_le_bytes());
    body.extend_from_slice(&0x0020_0000u32.to_le_bytes());
    bytes.extend_from_slice(&[0x80 | 4, 0, 0, body.len() as u8]);
    bytes.extend_from_slice(&body);
    assert_eq!(bytes.len(), 54);
    assert!(matches!(
        decode(&bytes, &Limits::default()),
        Err(Error::Bad(_))
    ));
    // A block longer than the file.
    let mut cut = flac[..8 + 34].to_vec();
    cut.extend_from_slice(&[0x80 | 2, 0xFF, 0xFF, 0xFF]);
    assert_eq!(
        decode(&cut, &Limits::default()).unwrap_err(),
        Error::Truncated
    );
    // A comment count over the tag ceiling's reach.
    let mut many = flac[..8 + 34].to_vec();
    let mut body = vec![0u8; 4];
    body.extend_from_slice(&5000u32.to_le_bytes());
    body.extend(std::iter::repeat_n(0u8, 5000 * 4));
    many[4] &= 0x7F;
    many.extend_from_slice(&[0x80 | 4, 0, (body.len() >> 8) as u8, body.len() as u8]);
    many.extend_from_slice(&body);
    let l = Limits {
        max_tags: 100,
        ..Limits::default()
    };
    assert_eq!(decode(&many, &l).unwrap_err(), Error::TooBig("tags"));
}

#[test]
fn samples_are_held_to_streaminfos_depth() {
    let l = Limits::default();
    let (good, _) = flac(2000, 1);
    // STREAMINFO says 8 bits, the frames hold 16-bit values. The depth is the
    // top bit of block byte 12 (file byte 20, bit 0) and the high nibble of
    // block byte 13 (file byte 21).
    let mut b = good.clone();
    b[20] &= !1;
    b[21] = (b[21] & 0x0F) | (7 << 4);
    assert!(matches!(decode(&b, &l).unwrap_err(), Error::Bad(m) if m.contains("outside")));
    // A depth no frame can have (13 bits).
    let mut b = good.clone();
    b[20] &= !1;
    b[21] = (b[21] & 0x0F) | (12 << 4);
    assert!(matches!(decode(&b, &l).unwrap_err(), Error::Bad(m) if m.contains("depth")));
    // A fixed predictor whose residual overshoots 16 bits.
    let mut f = Flac::new(44_100, 16, 1);
    f.subs = vec![Sub::Fixed(1)];
    f.bump = 40_000;
    let pcm = vec![30_000i32; 100];
    let err = decode(&f.encode(&pcm), &l).unwrap_err();
    assert!(
        matches!(&err, Error::Bad(m) if m.contains("outside")),
        "{err:?}"
    );
}
