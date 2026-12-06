//! Hostile files: an unknown size where none is allowed, sizes past their
//! parent or the buffer, nesting, lace counts and sizes that overflow, Cues
//! that point nowhere, and the caps. Each is an `Error`, never a panic, and
//! the work stays linear in the input.

// The tests spell `0x80 | 0` and clone a track to say what each case is.
#![allow(clippy::cloned_ref_to_slice_refs, clippy::identity_op)]

mod common;
use common::*;
use kaiwebm::{Demuxer, Error, Limits};

fn head() -> Vec<u8> {
    [
        info(1_000_000),
        tracks(&[video_track(1), audio_track(2, None)]),
    ]
    .concat()
}

/// Open and drain; the first error, or the number of frames.
fn run(bytes: &[u8]) -> Result<usize, Error> {
    run_with(bytes, Limits::default())
}

fn run_with(bytes: &[u8], lim: Limits) -> Result<usize, Error> {
    let mut d = Demuxer::with_limits(bytes, lim)?;
    let mut n = 0;
    while d.next_frame()?.is_some() {
        n += 1;
    }
    Ok(n)
}

fn with_cluster(children: &[Vec<u8>]) -> Vec<u8> {
    file(&[head(), cluster(0, children)])
}

#[test]
fn the_sample_is_good_and_every_strict_prefix_is_refused() {
    let (b, _) = sample();
    assert_eq!(run(&b), Ok(6));
    for n in 0..b.len() {
        assert!(run(&b[..n]).is_err(), "prefix {n} of {} was taken", b.len());
    }
}

#[test]
fn an_unknown_size_is_refused_outside_segment_and_cluster() {
    let u = |i: u32, body: &[u8]| el_unknown(i, body);
    let tr = tracks(&[video_track(1)]);
    let cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "ebml header",
            [
                u(0x1A45DFA3, &[uel(0x4286, 1), sbl(0x4282, "webm")].concat()),
                segment(&[tr.clone()]),
            ]
            .concat(),
        ),
        ("info", file(&[u(0x1549A966, &[]), tr.clone()])),
        ("tracks", file(&[u(0x1654AE6B, &video_track(1))])),
        (
            "track entry",
            file(&[el(0x1654AE6B, &u(0xAE, &[uel(0xD7, 1)].concat()))]),
        ),
        ("cues", file(&[tr.clone(), u(0x1C53BB6B, &[])])),
        ("other top-level", file(&[tr.clone(), u(0x1254C367, &[])])),
        (
            "before the segment",
            [header("webm"), u(0xEC, &[]), segment(&[tr.clone()])].concat(),
        ),
        (
            "simple block",
            file(&[
                tr.clone(),
                cluster(0, &[u(0xA3, &block_body(1, 0, 0, b"x"))]),
            ]),
        ),
        (
            "block group",
            file(&[tr.clone(), cluster(0, &[u(0xA0, &[])])]),
        ),
        (
            "block",
            file(&[
                tr.clone(),
                cluster(0, &[el(0xA0, &u(0xA1, &block_body(1, 0, 0, b"x")))]),
            ]),
        ),
        (
            "cue point",
            file(&[tr.clone(), el(0x1C53BB6B, &u(0xBB, &[]))]),
        ),
        (
            "video",
            file(&[el(
                0x1654AE6B,
                &el(0xAE, &[uel(0xD7, 1), u(0xE0, &[])].concat()),
            )]),
        ),
        (
            "timecode inside an unknown cluster",
            file(&[tr.clone(), u(0x1F43B675, &u(0xE7, &[]))]),
        ),
    ];
    for (what, b) in cases {
        assert_eq!(run(&b), Err(Error::UnknownSize), "{what}");
    }
}

#[test]
fn a_size_past_its_parent_or_the_buffer_is_refused() {
    let tr = tracks(&[video_track(1)]);
    // A track entry that claims more than its Tracks holds.
    let mut e = video_track(1);
    e[1] += 40; // the size byte of the entry (small: one byte)
    assert_eq!(run(&file(&[el(0x1654AE6B, &e)])), Err(Error::PastEnd));
    // A cluster that claims more than the segment holds.
    let mut c = cluster(0, &[simple_block(1, 0, KEY, b"x")]);
    c[4] += 20;
    assert_eq!(run(&file(&[tr.clone(), c])), Err(Error::PastEnd));
    // A block whose size runs past its cluster.
    let mut b = simple_block(1, 0, KEY, b"xyz");
    b[1] += 5;
    assert_eq!(
        run(&file(&[tr.clone(), cluster(0, &[b])])),
        Err(Error::PastEnd)
    );
    // A segment that claims 2^56 - 2 bytes of a short buffer.
    let bytes = [
        header("webm"),
        vec![
            0x18, 0x53, 0x80, 0x67, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFE,
        ],
        tr.clone(),
    ]
    .concat();
    assert_eq!(run(&bytes), Err(Error::PastEnd));
    // The EBML header past the buffer.
    assert_eq!(
        run(&[0x1A, 0x45, 0xDF, 0xA3, 0x84, 1, 2]),
        Err(Error::PastEnd)
    );
    // A size field cut short, an id cut short.
    assert_eq!(
        run(&[0x1A, 0x45, 0xDF, 0xA3, 0x01, 0, 0]),
        Err(Error::Truncated)
    );
    assert_eq!(run(&[0x1A, 0x45]), Err(Error::Truncated));
    // An unknown-size cluster whose child runs past the segment.
    let mut child = simple_block(1, 0, KEY, b"xyz");
    child[1] += 9;
    let bad = el_unknown(0x1F43B675, &[uel(0xE7, 0), child].concat());
    // Refused at open: only the scan for the cluster's end has seen it.
    assert_eq!(
        Demuxer::new(&file(&[tr.clone(), bad])).err(),
        Some(Error::PastEnd)
    );
    // The same after a child that fits, and with the child's size field
    // itself cut off by the end of the buffer.
    let mut child = simple_block(1, 0, KEY, b"xyz");
    child[1] += 9;
    let bad = el_unknown(
        0x1F43B675,
        &[uel(0xE7, 0), simple_block(1, 0, KEY, b"ok"), child].concat(),
    );
    assert_eq!(
        Demuxer::new(&file(&[tr.clone(), bad])).err(),
        Some(Error::PastEnd)
    );
    let cut = [
        header("webm"),
        el_unknown(
            0x18538067,
            &[tr, el_unknown(0x1F43B675, &uel(0xE7, 0))].concat(),
        ),
    ]
    .concat();
    let mut cut = cut;
    cut.push(0xA3); // an id, and then the buffer ends
    assert_eq!(Demuxer::new(&cut).err(), Some(Error::Truncated));
}

#[test]
fn a_bad_id_or_size_is_refused() {
    assert_eq!(run(&[0x00, 0x45, 0xDF, 0xA3]), Err(Error::BadId));
    assert_eq!(run(&[0x08, 0x45, 0xDF, 0xA3, 0, 0]), Err(Error::BadId)); // a five-byte id
    assert_eq!(
        run(&[0x1A, 0x45, 0xDF, 0xA3, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
        Err(Error::BadSize)
    );
    assert_eq!(run(&[]), Err(Error::BadHeader));
    assert_eq!(run(&[0xEC, 0x80]), Err(Error::BadHeader)); // a Void first
    assert!(run(b"RIFF....WEBPVP8 ").is_err()); // some other format
}

#[test]
fn the_header_must_be_webm_or_matroska() {
    let seg = segment(&[head()]);
    assert_eq!(
        run(&[header("avi"), seg.clone()].concat()),
        Err(Error::BadHeader)
    );
    assert_eq!(
        run(&[header(""), seg.clone()].concat()),
        Err(Error::BadHeader)
    );
    assert_eq!(
        run(&[el(0x1A45DFA3, &uel(0x4286, 1)), seg.clone()].concat()),
        Err(Error::BadHeader)
    );
    assert_eq!(run(&header("webm")), Err(Error::NoSegment));
    assert_eq!(
        run(&[header("webm"), el(0xEC, &[0; 4])].concat()),
        Err(Error::NoSegment)
    );
    assert_eq!(run(&file(&[info(1_000_000)])), Err(Error::NoTracks));
    assert_eq!(
        run(&file(&[info(1_000_000), tracks(&[])])),
        Err(Error::NoTracks)
    );
}

#[test]
fn deep_nesting_is_skipped_without_recursion() {
    // Three thousand elements of an id this crate does not read (0x4D80),
    // each the only child of the one before. A parser that recursed into
    // them would be three thousand frames deep; this one steps over the
    // outermost by its size, so the work is the one header.
    let mut inner: Vec<u8> = vec![];
    for _ in 0..3_000 {
        inner = el(0x4D80, &inner);
    }
    let bytes = file(&[
        head(),
        el(0x1254C367, &inner),
        cluster(0, &[simple_block(1, 0, KEY, b"x")]),
    ]);
    assert_eq!(run(&bytes), Ok(1));
    let d = Demuxer::new(&bytes).unwrap();
    assert!(
        d.work() < 40,
        "{} headers for a file with {} bytes",
        d.work(),
        bytes.len()
    );
    // Masters nested inside masters this crate reads: skipped as unknown.
    let nested_cluster = cluster(
        0,
        &[
            cluster(5, &[simple_block(1, 0, KEY, b"in")]),
            simple_block(1, 0, KEY, b"out"),
        ],
    );
    let b = file(&[head(), nested_cluster]);
    let mut d = Demuxer::new(&b).unwrap();
    assert_eq!(d.next_frame().unwrap().unwrap().data, b"out");
    assert_eq!(d.next_frame(), Ok(None));
    // A track entry inside a track entry, a Tracks inside Video.
    let tangled = el(
        0xAE,
        &[
            uel(0xD7, 1),
            uel(0x83, 1),
            sbl(0x86, "V_VP9"),
            video_track(2),
            el(
                0xE0,
                &[uel(0xB0, 4), uel(0xBA, 4), el(0x1654AE6B, &video_track(3))].concat(),
            ),
        ]
        .concat(),
    );
    let tangled_file = file(&[tracks(&[tangled])]);
    let d = Demuxer::new(&tangled_file).unwrap();
    assert_eq!(d.tracks().len(), 1);
}

#[test]
fn an_unknown_size_cluster_ends_at_what_cannot_be_inside_one() {
    // The cluster ends at the Cues, though its size is unknown.
    let c = el_unknown(
        0x1F43B675,
        &[uel(0xE7, 0), simple_block(1, 0, KEY, b"x")].concat(),
    );
    let b = file(&[head(), c, cues(&[])]);
    let mut d = Demuxer::new(&b).unwrap();
    assert_eq!(d.cluster_count(), 1);
    assert_eq!(d.next_frame().unwrap().unwrap().data, b"x");
    assert_eq!(d.next_frame(), Ok(None));
    // Cluster ids inside it start the next cluster, not nest.
    let c = [
        el_unknown(
            0x1F43B675,
            &[uel(0xE7, 0), simple_block(1, 0, KEY, b"a")].concat(),
        ),
        el_unknown(
            0x1F43B675,
            &[uel(0xE7, 9), simple_block(1, 0, KEY, b"b")].concat(),
        ),
    ]
    .concat();
    assert_eq!(
        Demuxer::new(&file(&[head(), c])).unwrap().cluster_count(),
        2
    );
    // Something that is not an element inside one is refused.
    let c = el_unknown(0x1F43B675, &[uel(0xE7, 0), vec![0x00, 0x01]].concat());
    assert_eq!(run(&file(&[head(), c])), Err(Error::BadId));
}

fn laced(flags: u8, payload: &[u8]) -> Result<usize, Error> {
    run(&file(&[
        head(),
        cluster(0, &[simple_block(2, 0, flags, payload)]),
    ]))
}

#[test]
fn lace_counts_and_sizes_that_do_not_fit_are_refused() {
    // Xiph: a size past the payload, a sum that is, a size that never ends,
    // a header cut short, a count with no sizes.
    assert_eq!(laced(XIPH, &[1, 200, 1, 2]), Err(Error::BadLace));
    assert_eq!(laced(XIPH, &[2, 255, 255, 1, 9, 9]), Err(Error::BadLace));
    assert_eq!(
        laced(XIPH, &[[1].to_vec(), vec![255; 100_000]].concat()),
        Err(Error::BadLace)
    );
    assert_eq!(laced(XIPH, &[3, 1, 1]), Err(Error::BadLace));
    assert_eq!(laced(XIPH, &[255]), Err(Error::BadLace));
    assert_eq!(laced(XIPH, &[]), Err(Error::BadLace));
    assert_eq!(laced(XIPH, &[0]), Ok(1)); // one frame, no sizes, no bytes
    // EBML: a first size of 2^56 - 2, a delta that goes negative, a size
    // field cut short, an all-ones size.
    assert_eq!(
        laced(
            EBML_LACE,
            &[
                [1, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFE].to_vec(),
                vec![0; 4]
            ]
            .concat()
        ),
        Err(Error::BadLace)
    );
    assert_eq!(
        laced(EBML_LACE, &[2, 0x80 | 5, 0x80 | 0, 1, 2, 3, 4, 5, 6]),
        Err(Error::BadLace)
    ); // 5 + (0 - 63)
    assert_eq!(laced(EBML_LACE, &[2, 0x80 | 5]), Err(Error::BadLace));
    assert_eq!(laced(EBML_LACE, &[2, 0x40]), Err(Error::BadLace));
    assert_eq!(laced(EBML_LACE, &[1, 0xFF, 1, 2]), Err(Error::BadLace)); // 127 > payload
    assert_eq!(
        laced(EBML_LACE, &[2, 0x80 | 3, 0x80 | 127, 1, 2, 3]),
        Err(Error::BadLace)
    ); // 3 + 64 overruns
    // A zero first size and a zero last frame are not refused (empty frames).
    assert_eq!(laced(EBML_LACE, &[1, 0x80 | 0, 7, 7]), Ok(2));
    // Fixed: not divisible, and a frame of no bytes.
    assert_eq!(laced(FIXED, &[2, 1, 2, 3, 4]), Err(Error::BadLace));
    assert_eq!(laced(FIXED, &[255]), Err(Error::BadLace));
    assert_eq!(laced(FIXED, &[1]), Err(Error::BadLace));
    assert_eq!(laced(FIXED, &[]), Err(Error::BadLace));
    // 256 frames fit when each has a byte.
    assert_eq!(
        laced(FIXED, &[[255].to_vec(), vec![1; 256]].concat()),
        Ok(256)
    );
}

#[test]
fn a_lace_past_the_cap_is_refused() {
    let lim = Limits {
        max_lace: 4,
        ..Limits::default()
    };
    let p = |n: u8| [vec![n - 1], vec![1u8; n as usize]].concat();
    let one = |n| {
        run_with(
            &file(&[head(), cluster(0, &[simple_block(2, 0, FIXED, &p(n))])]),
            lim,
        )
    };
    assert_eq!(one(4), Ok(4));
    assert_eq!(one(5), Err(Error::TooMany));
}

#[test]
fn blocks_that_cannot_be_read_are_refused() {
    assert_eq!(
        run(&with_cluster(&[simple_block(9, 0, KEY, b"x")])),
        Err(Error::BadBlock)
    ); // no track 9
    assert_eq!(
        run(&with_cluster(&[el(0xA3, &[0x81, 0, 0])])),
        Err(Error::BadBlock)
    ); // three bytes short
    assert_eq!(
        run(&with_cluster(&[el(0xA3, &[0x81, 0])])),
        Err(Error::BadBlock)
    );
    assert_eq!(run(&with_cluster(&[el(0xA3, &[])])), Err(Error::BadBlock));
    assert_eq!(
        run(&with_cluster(&[el(0xA3, &[0x40])])),
        Err(Error::BadBlock)
    ); // a track vint cut short
    assert_eq!(
        run(&with_cluster(&[el(0xA3, &[0x00, 0, 0, 0])])),
        Err(Error::BadBlock)
    ); // not a vint at all
    assert_eq!(run(&with_cluster(&[el(0xA0, &[])])), Err(Error::BadBlock)); // a group with no block
    let two = el(
        0xA0,
        &[
            el(0xA1, &block_body(1, 0, 0, b"a")),
            el(0xA1, &block_body(1, 0, 0, b"b")),
        ]
        .concat(),
    );
    assert_eq!(run(&with_cluster(&[two])), Err(Error::BadBlock));
    // A block before its cluster has a Timecode.
    let c = el(0x1F43B675, &simple_block(1, 0, KEY, b"x"));
    assert_eq!(run(&file(&[head(), c])), Err(Error::BadBlock));
    // After an error the demuxer yields nothing more.
    let b = with_cluster(&[
        simple_block(1, 0, KEY, b"ok"),
        simple_block(9, 0, KEY, b"x"),
        simple_block(1, 0, KEY, b"later"),
    ]);
    let mut d = Demuxer::new(&b).unwrap();
    assert!(d.next_frame().unwrap().is_some());
    assert_eq!(d.next_frame(), Err(Error::BadBlock));
    assert_eq!(d.next_frame(), Ok(None));
}

#[test]
fn timestamps_that_overflow_are_refused() {
    let one = |scale: u64, tc: u64, rel: i16| {
        let h = [info(scale), tracks(&[video_track(1)])].concat();
        run(&file(&[
            h,
            el(
                0x1F43B675,
                &[uel(0xE7, tc), simple_block(1, rel, KEY, b"x")].concat(),
            ),
        ]))
    };
    assert_eq!(one(1_000_000, u64::MAX, 0), Err(Error::Overflow));
    assert_eq!(one(1_000_000, i64::MAX as u64, 5), Err(Error::Overflow));
    assert_eq!(one(1_000_000, 1 << 50, 0), Err(Error::Overflow)); // times the scale
    assert_eq!(one(u64::MAX, 1, 0), Err(Error::BadValue));
    assert_eq!(one(0, 1, 0), Err(Error::BadValue));
    assert_eq!(one(1_000_000, 1 << 40, 0), Ok(1)); // 1.1e18 ns: fits
    assert!(one(1, 0, i16::MIN).is_ok());
    // A block duration that overflows when scaled.
    let h = [info(1_000_000), tracks(&[video_track(1)])].concat();
    let c = cluster(0, &[block_group(1, 0, 0, b"x", &[uel(0x9B, u64::MAX)])]);
    assert_eq!(run(&file(&[h, c])), Err(Error::Overflow));
}

#[test]
fn a_cue_that_points_nowhere_is_refused() {
    let (good, _) = sample();
    assert_eq!(run(&good), Ok(6));
    let build = |cue_el: Vec<u8>| {
        let c1 = cluster(0, &[simple_block(1, 0, KEY, b"v")]);
        file(&[head(), c1, cue_el])
    };
    // Past the end of the segment, and at the very edge of it.
    assert_eq!(
        Demuxer::new(&build(cues(&[cue(0, 1, 1 << 40)]))).err(),
        Some(Error::BadCue)
    );
    assert_eq!(
        Demuxer::new(&build(cues(&[cue(0, 1, u64::MAX)]))).err(),
        Some(Error::BadCue)
    );
    let b = build(cues(&[cue(0, 1, 0)]));
    assert!(Demuxer::new(&b).is_ok());
    // A track the file does not have; a cue with a part missing.
    assert_eq!(
        Demuxer::new(&build(cues(&[cue(0, 7, 0)]))).err(),
        Some(Error::BadCue)
    );
    let no_time = el(0xBB, &el(0xB7, &[uel(0xF7, 1), uel(0xF1, 0)].concat()));
    assert_eq!(
        Demuxer::new(&build(cues(&[no_time]))).err(),
        Some(Error::BadCue)
    );
    let no_pos = el(0xBB, &[uel(0xB3, 0), el(0xB7, &uel(0xF7, 1))].concat());
    assert_eq!(
        Demuxer::new(&build(cues(&[no_pos]))).err(),
        Some(Error::BadCue)
    );
    // Inside the file but not at a cluster: refused when seeking to it.
    let inside = head().len() as u64 + 3;
    let f = build(cues(&[cue(0, 1, inside)]));
    let mut d = Demuxer::new(&f).unwrap();
    assert_eq!(d.seek(0, None), Err(Error::BadCue));
    // At the Cues themselves (in the file, not a cluster).
    let (cluster_len, head_len) = (
        cluster(0, &[simple_block(1, 0, KEY, b"v")]).len() as u64,
        head().len() as u64,
    );
    let f = build(cues(&[cue(0, 1, head_len + cluster_len)]));
    let mut d = Demuxer::new(&f).unwrap();
    assert_eq!(d.seek(0, None), Err(Error::BadCue));
}

#[test]
fn the_caps_are_held() {
    let (b, _) = sample();
    let lim = |f: fn(&mut Limits)| {
        let mut l = Limits::default();
        f(&mut l);
        l
    };
    assert_eq!(run_with(&b, lim(|l| l.max_tracks = 1)), Err(Error::TooMany));
    assert_eq!(run_with(&b, lim(|l| l.max_tracks = 2)), Ok(6));
    assert_eq!(
        run_with(&b, lim(|l| l.max_clusters = 1)),
        Err(Error::TooMany)
    );
    assert_eq!(run_with(&b, lim(|l| l.max_cues = 2)), Err(Error::TooMany));
    assert_eq!(run_with(&b, lim(|l| l.max_cues = 3)), Ok(6));
    assert_eq!(run_with(&b, lim(|l| l.max_frames = 5)), Err(Error::TooMany));
    assert_eq!(run_with(&b, lim(|l| l.max_frames = 6)), Ok(6));
    // Frames in laced blocks count one by one.
    let p = [vec![255], vec![1u8; 256]].concat();
    let big = file(&[
        head(),
        cluster(
            0,
            &[simple_block(2, 0, FIXED, &p), simple_block(2, 0, FIXED, &p)],
        ),
    ]);
    assert_eq!(
        run_with(&big, lim(|l| l.max_frames = 511)),
        Err(Error::TooMany)
    );
    assert_eq!(run_with(&big, lim(|l| l.max_frames = 512)), Ok(512));
    // More tracks than the default cap.
    let many: Vec<Vec<u8>> = (1..=200).map(video_track).collect();
    assert_eq!(
        Demuxer::new(&file(&[tracks(&many)])).err(),
        Some(Error::TooMany)
    );
}

#[test]
fn tracks_that_make_no_sense_are_refused() {
    let entry = |parts: &[Vec<u8>]| file(&[tracks(&[el(0xAE, &parts.concat())])]);
    let v = || el(0xE0, &[uel(0xB0, 2), uel(0xBA, 2)].concat());
    let ok = [uel(0xD7, 1), uel(0x83, 1), sbl(0x86, "V_VP9"), v()];
    assert!(Demuxer::new(&entry(&ok)).is_ok());
    assert_eq!(Demuxer::new(&entry(&ok[1..])).err(), Some(Error::BadTrack)); // no number
    assert_eq!(
        Demuxer::new(&entry(&[
            uel(0xD7, 0),
            uel(0x83, 1),
            sbl(0x86, "V_VP9"),
            v()
        ]))
        .err(),
        Some(Error::BadTrack)
    );
    assert_eq!(
        Demuxer::new(&entry(&[ok[0].clone(), ok[2].clone(), v()])).err(),
        Some(Error::BadTrack)
    ); // no type
    assert_eq!(
        Demuxer::new(&entry(&[ok[0].clone(), ok[1].clone(), v()])).err(),
        Some(Error::BadTrack)
    ); // no codec
    // A video track with no Video element has no size to give; an audio track
    // with no Audio element has the spec's defaults.
    let bare = entry(&[ok[0].clone(), ok[1].clone(), sbl(0x86, "V_VP9")]);
    assert_eq!(Demuxer::new(&bare).unwrap().tracks()[0].video, None);
    let bare = entry(&[uel(0xD7, 1), uel(0x83, 2), sbl(0x86, "A_OPUS")]);
    let a = Demuxer::new(&bare).unwrap().tracks()[0].audio.unwrap();
    assert_eq!(
        (a.sampling_frequency, a.channels, a.bit_depth),
        (8000.0, 1, None)
    );
    let v0 = el(0xE0, &[uel(0xB0, 0), uel(0xBA, 2)].concat());
    assert_eq!(
        Demuxer::new(&entry(&[ok[0].clone(), ok[1].clone(), ok[2].clone(), v0])).err(),
        Some(Error::BadTrack)
    );
    let big = el(0xE0, &[uel(0xB0, 1 << 33), uel(0xBA, 2)].concat());
    assert_eq!(
        Demuxer::new(&entry(&[ok[0].clone(), ok[1].clone(), ok[2].clone(), big])).err(),
        Some(Error::BadValue)
    );
    let a0 = el(0xE1, &uel(0x9F, 0));
    assert_eq!(
        Demuxer::new(&entry(&[
            uel(0xD7, 1),
            uel(0x83, 2),
            sbl(0x86, "A_OPUS"),
            a0
        ]))
        .err(),
        Some(Error::BadTrack)
    );
    // A codec id with a control character, an empty one, a long one.
    for bad in ["V\nVP9", "", &"V".repeat(65)] {
        let e = entry(&[ok[0].clone(), ok[1].clone(), el(0x86, bad.as_bytes()), v()]);
        assert_eq!(Demuxer::new(&e).err(), Some(Error::BadValue), "{bad:?}");
    }
    // Compression or encryption is not WebM.
    let enc = el(0x6D80, &el(0x6240, &[]));
    assert_eq!(
        Demuxer::new(&entry(&[
            ok[0].clone(),
            ok[1].clone(),
            ok[2].clone(),
            v(),
            enc
        ]))
        .err(),
        Some(Error::Unsupported)
    );
    // Two tracks with a number; two Tracks; two Infos; a float that is NaN.
    let t = video_track(1);
    assert_eq!(
        Demuxer::new(&file(&[tracks(&[t.clone(), t.clone()])])).err(),
        Some(Error::DuplicateTrack)
    );
    assert_eq!(
        Demuxer::new(&file(&[tracks(&[t.clone()]), tracks(&[t.clone()])])).err(),
        Some(Error::Duplicate)
    );
    assert_eq!(
        Demuxer::new(&file(&[info(1), info(1), tracks(&[t.clone()])])).err(),
        Some(Error::Duplicate)
    );
    let nan = el(0x1549A966, &el(0x4489, &f64::NAN.to_be_bytes()));
    assert_eq!(
        Demuxer::new(&file(&[nan, tracks(&[t.clone()])])).err(),
        Some(Error::BadValue)
    );
    let nine = el(0x1549A966, &el(0x2AD7B1, &[0; 9]));
    assert_eq!(
        Demuxer::new(&file(&[nine, tracks(&[t])])).err(),
        Some(Error::BadValue)
    );
}

/// A small deterministic generator.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
}

#[test]
fn mutated_files_never_panic() {
    let (sample_bytes, _) = sample();
    let lace_p = [
        vec![2, 3, 255, 45],
        vec![1u8; 3],
        vec![2u8; 300],
        vec![3u8; 5],
    ]
    .concat();
    let laced_file = file(&[
        head(),
        cluster(
            7,
            &[
                simple_block(2, 3, XIPH, &lace_p),
                block_group(1, 0, 0, b"g", &[uel(0x9B, 4)]),
            ],
        ),
    ]);
    let seeds = [sample_bytes, laced_file];
    let mut rng = Lcg(0xC0DEC);
    let (mut ok, mut bad) = (0, 0);
    for i in 0..30_000 {
        let mut w = seeds[i % seeds.len()].clone();
        for _ in 0..1 + rng.next() % 4 {
            let at = rng.next() as usize % w.len();
            match rng.next() % 4 {
                0 => w[at] = rng.next() as u8,
                1 => w[at] ^= 1 << (rng.next() % 8),
                2 => w.truncate(at.max(1)),
                _ => w.insert(at, rng.next() as u8),
            }
        }
        match Demuxer::new(&w) {
            Ok(mut d) => {
                let _ = d.seek(rng.next() as i64 % 5_000_000_000, None);
                let mut n = 0;
                while let Ok(Some(_)) = d.next_frame() {
                    n += 1;
                    assert!(n < 100_000);
                }
                assert!(
                    d.work() <= 4 * w.len() as u64 + 64,
                    "work {} for {} bytes",
                    d.work(),
                    w.len()
                );
                ok += 1;
            }
            Err(_) => bad += 1,
        }
    }
    assert!(ok > 100 && bad > 100, "ok {ok}, bad {bad}");
}

/// Work is counted, not timed: it is bounded by a multiple of the input's
/// length for each shape of file that could make it grow faster.
#[test]
fn the_work_is_linear_in_the_input() {
    let work_of = |b: &[u8]| {
        let mut d = Demuxer::new(b).unwrap();
        while d.next_frame().unwrap().is_some() {}
        d.work()
    };
    // Many tiny blocks in one cluster, in two sizes of file.
    let many = |n: usize| {
        let blocks: Vec<Vec<u8>> = (0..n)
            .map(|i| simple_block(1, (i % 100) as i16, KEY, b"x"))
            .collect();
        file(&[head(), cluster(0, &blocks)])
    };
    let (small, big) = (many(10_000), many(40_000));
    let (ws, wb) = (work_of(&small), work_of(&big));
    assert!(
        ws <= small.len() as u64 && wb <= big.len() as u64,
        "{ws} {wb}"
    );
    assert!(
        wb <= ws * 5,
        "4x the input, {}x the work",
        wb as f64 / ws as f64
    );
    // Many empty clusters.
    let clusters: Vec<Vec<u8>> = (0..20_000).map(|i| cluster(i, &[])).collect();
    let b = file(&[head(), clusters.concat()]);
    assert!(work_of(&b) <= 2 * b.len() as u64);
    // An unknown-size cluster with a hundred thousand children is scanned
    // twice at most, and not once per child.
    let kids: Vec<u8> = [
        uel(0xE7, 0),
        (0..100_000)
            .flat_map(|_| el(0xEC, &[]))
            .collect::<Vec<u8>>(),
    ]
    .concat();
    let b = file(&[head(), el_unknown(0x1F43B675, &kids)]);
    assert!(
        work_of(&b) <= 2 * b.len() as u64,
        "{} for {}",
        work_of(&b),
        b.len()
    );
    // Lace headers. A Xiph size of 1000 is a real run of 255s (255, 255, 255,
    // 235); a block of 255 empty frames is the heaviest per byte.
    let real_run = [vec![1, 255, 255, 255, 235], vec![7u8; 1000], vec![8u8; 5]].concat();
    let empties = [vec![254u8], vec![0u8; 254]].concat();
    let ebml = [vec![254, 0x81], vec![0x80 | 63; 253], vec![9u8; 255]].concat();
    let fixed = [vec![254u8], vec![5u8; 255]].concat();
    let max = |lace: &[u8], flags: u8| {
        let blocks: Vec<Vec<u8>> = (0..500).map(|_| simple_block(2, 0, flags, lace)).collect();
        file(&[head(), cluster(0, &blocks)])
    };
    for (what, b) in [
        ("xiph run of 255s", max(&real_run, XIPH)),
        ("255 empty xiph frames", max(&empties, XIPH)),
        ("ebml lacing", max(&ebml, EBML_LACE)),
        ("fixed lacing", max(&fixed, FIXED)),
    ] {
        let w = work_of(&b);
        assert!(w <= 3 * b.len() as u64, "{what}: {w} for {}", b.len());
    }
    // Cues are read at open: five thousand of them cost their headers once.
    let many: Vec<Vec<u8>> = (0..5000).map(|i| cue(i, 1, 0)).collect();
    let b = file(&[
        head(),
        cluster(0, &[simple_block(1, 0, KEY, b"x")]),
        cues(&many),
    ]);
    let d = Demuxer::new(&b).unwrap();
    assert!(
        d.work() <= 3 * b.len() as u64,
        "{} for {}",
        d.work(),
        b.len()
    );
    // The sample's Cues for a long file: a seek touches each cue once.
    let (s, _) = sample();
    let mut d = Demuxer::new(&s).unwrap();
    let before = d.work();
    d.seek(0, None).unwrap();
    assert_eq!(d.work() - before, d.cues().len() as u64);
}

fn with_track(extra: &[Vec<u8>], c: Vec<u8>) -> Vec<u8> {
    let entry = el(
        0xAE,
        &[
            uel(0xD7, 1),
            uel(0x83, 2),
            sbl(0x86, "A_OPUS"),
            extra.concat(),
        ]
        .concat(),
    );
    file(&[info(1_000_000), tracks(&[entry]), c])
}

#[test]
fn a_huge_default_duration_matters_only_to_a_lace() {
    let dur = uel(0x23E383, u64::MAX);
    let plain = cluster(
        5,
        &[simple_block(1, 0, KEY, b"x"), simple_block(1, 1, KEY, b"y")],
    );
    assert_eq!(run(&with_track(&[dur.clone()], plain)), Ok(2));
    let two = [vec![1, 1], vec![1u8], vec![2u8; 2]].concat();
    let laced = cluster(5, &[simple_block(1, 0, XIPH, &two)]);
    assert_eq!(
        run(&with_track(&[dur], laced.clone())),
        Err(Error::Overflow)
    );
    // A step that fits one frame but not the third, and one that fits but
    // adds past the end of the range.
    let three = [vec![2, 1, 1], vec![1u8; 3]].concat();
    let c3 = cluster(5, &[simple_block(1, 0, XIPH, &three)]);
    assert_eq!(
        run(&with_track(&[uel(0x23E383, 1 << 62)], c3.clone())),
        Err(Error::Overflow)
    );
    let late = cluster(
        i64::MAX as u64 / 1_000_000,
        &[simple_block(1, 0, XIPH, &two)],
    );
    assert_eq!(
        run(&with_track(&[uel(0x23E383, 20_000_000)], late)),
        Err(Error::Overflow)
    );
    assert_eq!(run(&with_track(&[uel(0x23E383, 20_000_000)], c3)), Ok(3));
}

#[test]
fn strings_padded_with_zero_bytes_are_read_and_an_empty_language_is_english() {
    // RFC 8794 13: a string may be padded with zero bytes.
    let padded = [
        el(0x1A45DFA3, &sbl(0x4282, "webm\0\0\0")),
        segment(&[head()]),
    ]
    .concat();
    assert!(Demuxer::new(&padded).is_ok());
    let all_nul = [el(0x1A45DFA3, &el(0x4282, &[0, 0])), segment(&[head()])].concat();
    assert_eq!(Demuxer::new(&all_nul).err(), Some(Error::BadHeader));
    let lang = |bytes: &[u8]| {
        let f = with_track(&[sbl(0x86, "A_OPUS"), el(0x22B59C, bytes)], cluster(0, &[]));
        Demuxer::new(&f).map(|d| d.tracks()[0].language.map(String::from))
    };
    assert_eq!(lang(b"fra\0"), Ok(Some("fra".into())));
    assert_eq!(lang(b""), Ok(Some("eng".into())));
    assert_eq!(lang(b"\0\0"), Ok(Some("eng".into())));
    assert_eq!(lang(b"f\0a"), Err(Error::BadValue)); // a zero inside is no padding
    let codec = with_track(&[], cluster(0, &[]));
    assert_eq!(Demuxer::new(&codec).unwrap().tracks()[0].codec_id, "A_OPUS");
    let e = el(
        0xAE,
        &[
            uel(0xD7, 1),
            uel(0x83, 1),
            el(0x86, b"V_VP9\0\0"),
            el(0xE0, &[uel(0xB0, 2), uel(0xBA, 2)].concat()),
        ]
        .concat(),
    );
    let f = file(&[tracks(&[e])]);
    assert_eq!(Demuxer::new(&f).unwrap().tracks()[0].codec_id, "V_VP9");
}

#[test]
fn a_track_type_keeps_its_whole_value() {
    use kaiwebm::TrackKind;
    for (ty, want) in [
        (1, TrackKind::Video),
        (2, TrackKind::Audio),
        (0x11, TrackKind::Subtitle),
        (0x101, TrackKind::Other(0x101)),
        (0x21, TrackKind::Other(0x21)),
        (u64::MAX, TrackKind::Other(u64::MAX)),
    ] {
        let e = el(
            0xAE,
            &[
                uel(0xD7, 1),
                uel(0x83, ty),
                sbl(0x86, "X"),
                el(0xE0, &[uel(0xB0, 2), uel(0xBA, 2)].concat()),
                el(0xE1, &[]),
            ]
            .concat(),
        );
        let f = file(&[tracks(&[e])]);
        assert_eq!(
            Demuxer::new(&f).unwrap().tracks()[0].kind,
            want,
            "type {ty:#x}"
        );
    }
}

#[test]
fn seek_and_rewind_start_again_after_an_error() {
    let (good, _) = sample();
    // The second cluster is bad; the Cues still name both.
    let mut bad = good.clone();
    let at = bad.windows(2).rposition(|w| w == b"v2").unwrap();
    bad[at - 4] = 0x85; // v2's block now has a track number of 5
    let mut d = Demuxer::new(&bad).unwrap();
    assert_eq!(d.seek(1500 * 1_000_000, Some(1)).map(|c| c.time), Ok(1000));
    assert_eq!(d.next_frame(), Err(Error::BadBlock));
    assert_eq!(d.next_frame(), Ok(None));
    assert_eq!(d.seek(0, None).map(|c| c.time), Ok(0));
    assert_eq!(d.next_frame().unwrap().unwrap().data, b"v0");
    while let Ok(Some(_)) = d.next_frame() {}
    d.rewind();
    assert_eq!(d.next_frame().unwrap().unwrap().data, b"v0");
}
