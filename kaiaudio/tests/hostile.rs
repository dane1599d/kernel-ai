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
    // STREAMINFO's total is the low 36 bits of bytes 18..23 of the block
    // (after "fLaC" and the 4-byte block header): set them to 2^36 - 1.
    let at = 4 + 4 + 10;
    bytes[at] |= 0x0F;
    bytes[at + 1..at + 5].copy_from_slice(&[0xFF; 4]);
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
        if decode(&b, &Limits::default()).is_err() {
            refused += 1;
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
fn damaged_and_cut_oggs_never_panic() {
    let setup = setup_header(&codebook(1, 16, false, 0));
    let bytes = vorbis(ok_comment(), setup, ok_ident());
    for cut in 0..bytes.len() {
        assert!(
            decode(&bytes[..cut], &Limits::default()).is_err(),
            "cut {cut}"
        );
    }
    let mut seed = 7u64;
    for _ in 0..3000 {
        let mut b = bytes.clone();
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let at = (seed >> 33) as usize % b.len();
        b[at] ^= 1 << ((seed >> 20) % 8);
        // The page CRC refuses most; the call returning is the test.
        let _ = decode(&b, &Limits::default());
    }
}

#[test]
fn an_ogg_with_no_audio_end_is_not_a_clip() {
    let setup = setup_header(&codebook(1, 16, false, 0));
    // Three header pages and no end-of-stream: a cut file or a header-only one.
    let bytes = ogg_of(&[ok_ident(), ok_comment(), setup], false);
    assert!(decode(&bytes, &Limits::default()).is_err());
}
