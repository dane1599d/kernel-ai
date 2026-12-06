//! Hostile structure: an unknown size where none is allowed, sizes past their
//! parent or the buffer, bad ids, nesting, and where an unknown-size cluster
//! ends. Each is an `Error`, never a panic. (Laces, timestamps, tracks, Cues,
//! the caps and the work bound are in `hostile_values.rs`.)

// The tests spell `0x80 | 0` and clone a track to say what each case is.
#![allow(clippy::cloned_ref_to_slice_refs, clippy::identity_op)]

mod common;
use common::*;
use kaiwebm::{Demuxer, Error};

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
