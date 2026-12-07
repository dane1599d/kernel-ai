//! A small WebM writer for the tests: elements, sizes, and a sample file.
#![allow(dead_code)]

pub fn id(id: u32) -> Vec<u8> {
    id.to_be_bytes()
        .iter()
        .copied()
        .skip_while(|b| *b == 0)
        .collect()
}

/// A size, in the fewest bytes that hold it (never the reserved all-ones).
pub fn size(n: u64) -> Vec<u8> {
    for len in 1..=8usize {
        if n < (1u64 << (7 * len)) - 1 {
            return vint(n, len);
        }
    }
    unreachable!()
}

pub fn vint(n: u64, len: usize) -> Vec<u8> {
    let mut v = (n | (1u64 << (7 * len))).to_be_bytes().to_vec();
    v.drain(..8 - len);
    v
}

pub fn el(i: u32, body: &[u8]) -> Vec<u8> {
    [id(i), size(body.len() as u64), body.to_vec()].concat()
}

/// An element with the reserved unknown size.
pub fn el_unknown(i: u32, body: &[u8]) -> Vec<u8> {
    [
        id(i),
        vec![0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
        body.to_vec(),
    ]
    .concat()
}

pub fn uint(v: u64) -> Vec<u8> {
    let b = v.to_be_bytes();
    let skip = b.iter().take_while(|x| **x == 0).count().min(7);
    b[skip..].to_vec()
}

pub fn uel(i: u32, v: u64) -> Vec<u8> {
    el(i, &uint(v))
}

pub fn sel(i: u32, v: i64) -> Vec<u8> {
    let b = v.to_be_bytes();
    let mut k = 0;
    while k < 7 && ((b[k] == 0 && b[k + 1] & 0x80 == 0) || (b[k] == 0xFF && b[k + 1] & 0x80 != 0)) {
        k += 1;
    }
    el(i, &b[k..])
}

pub fn fel(i: u32, v: f64) -> Vec<u8> {
    el(i, &v.to_be_bytes())
}

pub fn sbl(i: u32, s: &str) -> Vec<u8> {
    el(i, s.as_bytes())
}

pub fn header(doc: &str) -> Vec<u8> {
    el(
        0x1A45DFA3,
        &[
            uel(0x4286, 1),
            sbl(0x4282, doc),
            uel(0x4287, 4),
            uel(0x4285, 2),
        ]
        .concat(),
    )
}

pub fn info(scale: u64) -> Vec<u8> {
    el(
        0x1549A966,
        &[uel(0x2AD7B1, scale), fel(0x4489, 2000.0)].concat(),
    )
}

pub fn video_track(n: u64) -> Vec<u8> {
    let video = el(
        0xE0,
        &[
            uel(0xB0, 320),
            uel(0xBA, 240),
            uel(0x54B0, 640),
            uel(0x54BA, 480),
        ]
        .concat(),
    );
    el(
        0xAE,
        &[
            uel(0xD7, n),
            uel(0x73C5, 100 + n),
            uel(0x83, 1),
            sbl(0x86, "V_VP9"),
            video,
        ]
        .concat(),
    )
}

pub fn audio_track(n: u64, default_ns: Option<u64>) -> Vec<u8> {
    let audio = el(
        0xE1,
        &[fel(0xB5, 48000.0), uel(0x9F, 2), uel(0x6264, 16)].concat(),
    );
    let mut b = [
        uel(0xD7, n),
        uel(0x83, 2),
        sbl(0x86, "A_OPUS"),
        el(0x63A2, b"OpusHead"),
        sbl(0x22B59C, "eng"),
        audio,
    ]
    .concat();
    if let Some(d) = default_ns {
        b.extend(uel(0x23E383, d));
    }
    el(0xAE, &b)
}

pub fn tracks(entries: &[Vec<u8>]) -> Vec<u8> {
    el(0x1654AE6B, &entries.concat())
}

/// A block's body: track, relative time, flags, payload.
pub fn block_body(track: u64, rel: i16, flags: u8, payload: &[u8]) -> Vec<u8> {
    [
        size(track),
        rel.to_be_bytes().to_vec(),
        vec![flags],
        payload.to_vec(),
    ]
    .concat()
}

pub fn simple_block(track: u64, rel: i16, flags: u8, payload: &[u8]) -> Vec<u8> {
    el(0xA3, &block_body(track, rel, flags, payload))
}

pub fn block_group(track: u64, rel: i16, flags: u8, payload: &[u8], extra: &[Vec<u8>]) -> Vec<u8> {
    el(
        0xA0,
        &[
            el(0xA1, &block_body(track, rel, flags, payload)),
            extra.concat(),
        ]
        .concat(),
    )
}

pub fn cluster(timecode: u64, children: &[Vec<u8>]) -> Vec<u8> {
    el(
        0x1F43B675,
        &[uel(0xE7, timecode), children.concat()].concat(),
    )
}

pub fn cue(time: u64, track: u64, cluster_pos: u64) -> Vec<u8> {
    let pos = el(0xB7, &[uel(0xF7, track), uel(0xF1, cluster_pos)].concat());
    el(0xBB, &[uel(0xB3, time), pos].concat())
}

pub fn cues(points: &[Vec<u8>]) -> Vec<u8> {
    el(0x1C53BB6B, &points.concat())
}

pub fn segment(parts: &[Vec<u8>]) -> Vec<u8> {
    el(0x18538067, &parts.concat())
}

pub fn file(parts: &[Vec<u8>]) -> Vec<u8> {
    [header("webm"), segment(parts)].concat()
}

/// Flags: keyframe.
pub const KEY: u8 = 0x80;
pub const XIPH: u8 = 0x02;
pub const FIXED: u8 = 0x04;
pub const EBML_LACE: u8 = 0x06;

/// A file with a video track (1) and an audio track (2), two clusters and
/// Cues for both. Timescale 1 ms. Returns the bytes and the segment-relative
/// positions of the two clusters.
pub fn sample() -> (Vec<u8>, [u64; 2]) {
    let head = [
        info(1_000_000),
        tracks(&[video_track(1), audio_track(2, None)]),
    ]
    .concat();
    let c1 = cluster(
        0,
        &[
            simple_block(1, 0, KEY, b"v0"),
            simple_block(2, 0, KEY, b"a0"),
            simple_block(1, 33, 0, b"v1"),
            block_group(2, 20, 0, b"a1", &[uel(0x9B, 20), sel(0xFB, -20)]),
        ],
    );
    let c2 = cluster(
        1000,
        &[
            simple_block(1, 0, KEY, b"v2"),
            block_group(1, 40, 0, b"v3", &[]),
        ],
    );
    let positions = [head.len() as u64, (head.len() + c1.len()) as u64];
    let cue_el = cues(&[
        cue(0, 1, positions[0]),
        cue(0, 2, positions[0]),
        cue(1000, 1, positions[1]),
    ]);
    (file(&[head, c1, c2, cue_el]), positions)
}

// ----- helpers the hostile tests share -----

use kaiwebm::{Demuxer, Error, Limits};

pub fn head() -> Vec<u8> {
    [
        info(1_000_000),
        tracks(&[video_track(1), audio_track(2, None)]),
    ]
    .concat()
}

/// Open and drain; the first error, or the number of frames.
pub fn run(bytes: &[u8]) -> Result<usize, Error> {
    run_with(bytes, Limits::default())
}

pub fn run_with(bytes: &[u8], lim: Limits) -> Result<usize, Error> {
    let mut d = Demuxer::with_limits(bytes, lim)?;
    let mut n = 0;
    while d.next_frame()?.is_some() {
        n += 1;
    }
    Ok(n)
}

pub fn with_cluster(children: &[Vec<u8>]) -> Vec<u8> {
    file(&[head(), cluster(0, children)])
}
