//! Small WebM files built here, demuxed to the frames they hold.

mod common;
use common::*;
use kaiwebm::{CuePoint, Demuxer, Error, Frame, TrackKind};

const MS: i64 = 1_000_000;

fn frames(d: &mut Demuxer) -> Vec<(u64, i64, bool, Vec<u8>)> {
    let mut v = vec![];
    while let Some(f) = d.next_frame().unwrap() {
        v.push((f.track, f.timestamp_ns, f.keyframe, f.data.to_vec()));
    }
    v
}

#[test]
fn the_sample_demuxes_to_its_frames() {
    let (bytes, _) = sample();
    let mut d = Demuxer::new(&bytes).unwrap();
    assert_eq!(d.cluster_count(), 2);
    let got = frames(&mut d);
    let want = vec![
        (1, 0, true, b"v0".to_vec()),
        (2, 0, true, b"a0".to_vec()),
        (1, 33 * MS, false, b"v1".to_vec()),
        (2, 20 * MS, false, b"a1".to_vec()), // a BlockGroup with a ReferenceBlock
        (1, 1000 * MS, true, b"v2".to_vec()),
        (1, 1040 * MS, true, b"v3".to_vec()), // a BlockGroup with none: a keyframe
    ];
    assert_eq!(got, want);
    assert_eq!(d.next_frame(), Ok(None));
}

#[test]
fn info_and_tracks_are_read() {
    let (bytes, _) = sample();
    let d = Demuxer::new(&bytes).unwrap();
    assert_eq!(d.info().timecode_scale, 1_000_000);
    assert_eq!(d.info().duration, Some(2000.0));
    let t = d.tracks();
    assert_eq!(t.len(), 2);
    assert_eq!(
        (t[0].number, t[0].kind, t[0].codec_id, t[0].uid),
        (1, TrackKind::Video, "V_VP9", Some(101))
    );
    let v = t[0].video.unwrap();
    assert_eq!(
        (v.width, v.height, v.display_width, v.display_height),
        (320, 240, Some(640), Some(480))
    );
    assert_eq!(
        (t[1].number, t[1].kind, t[1].codec_id),
        (2, TrackKind::Audio, "A_OPUS")
    );
    assert_eq!(t[1].codec_private, Some(&b"OpusHead"[..]));
    assert_eq!(t[1].language, Some("eng"));
    let a = t[1].audio.unwrap();
    assert_eq!(
        (a.sampling_frequency, a.channels, a.bit_depth),
        (48000.0, 2, Some(16))
    );
}

#[test]
fn a_block_group_carries_its_duration() {
    let (bytes, _) = sample();
    let mut d = Demuxer::new(&bytes).unwrap();
    let all: Vec<Frame> = std::iter::from_fn(|| d.next_frame().unwrap()).collect();
    assert_eq!(all[3].duration_ns, Some(20 * MS as u64));
    assert_eq!(all[0].duration_ns, None);
}

#[test]
fn the_timescale_scales_the_timestamps() {
    let head = [info(500_000), tracks(&[video_track(1)])].concat();
    let c = cluster(
        10,
        &[
            simple_block(1, -3, KEY, b"x"),
            simple_block(1, 5, 0x08, b"y"),
        ],
    );
    let bytes = file(&[head, c]);
    let mut d = Demuxer::new(&bytes).unwrap();
    let a = d.next_frame().unwrap().unwrap();
    assert_eq!(a.timestamp_ns, 7 * 500_000);
    let b = d.next_frame().unwrap().unwrap();
    assert_eq!(
        (b.timestamp_ns, b.keyframe, b.invisible),
        (15 * 500_000, false, true)
    );
}

#[test]
fn a_matroska_doctype_is_taken_too() {
    let (b, _) = sample();
    let (_, seg) = b.split_at(header("webm").len());
    let m = [header("matroska"), seg.to_vec()].concat();
    assert!(Demuxer::new(&m).is_ok());
}

#[test]
fn defaults_and_extra_elements_are_tolerated() {
    // No Info at all: the default scale of 1 ms. A Void and a CRC-32 around.
    let head = [
        el(0xEC, &[0; 5]),
        tracks(&[video_track(1)]),
        el(0xBF, &[0; 4]),
    ]
    .concat();
    let c = cluster(
        2,
        &[
            el(0xEC, &[0; 3]),
            simple_block(1, 0, KEY, b"x"),
            el(0xA7, &[0]),
        ],
    );
    let bytes = file(&[head, c, el(0x1254C367, b"tags are skipped")]);
    let mut d = Demuxer::new(&bytes).unwrap();
    assert_eq!(d.info().timecode_scale, 1_000_000);
    assert_eq!(d.next_frame().unwrap().unwrap().timestamp_ns, 2 * MS);
}

// ----- lacing -----

fn laced(flags: u8, payload: &[u8], default_ns: Option<u64>) -> Result<Vec<Vec<u8>>, Error> {
    let head = [info(1_000_000), tracks(&[audio_track(2, default_ns)])].concat();
    let c = cluster(100, &[simple_block(2, 0, flags, payload)]);
    let bytes = file(&[head, c]);
    let mut d = Demuxer::new(&bytes)?;
    let mut out = vec![];
    while let Some(f) = d.next_frame()? {
        out.push(f.data.to_vec());
    }
    Ok(out)
}

#[test]
fn xiph_lacing_round_trips() {
    // 3 frames: 3, 300 (255+45) and the rest (5).
    let (a, b, c) = (vec![1u8; 3], vec![2u8; 300], vec![3u8; 5]);
    let p = [vec![2, 3, 255, 45], a.clone(), b.clone(), c.clone()].concat();
    assert_eq!(laced(XIPH, &p, None).unwrap(), vec![a, b, c]);
    // A size that is an exact multiple of 255 ends in a zero byte.
    let p = [vec![1, 255, 0], vec![9u8; 255], vec![8u8; 2]].concat();
    assert_eq!(
        laced(XIPH, &p, None).unwrap(),
        vec![vec![9u8; 255], vec![8u8; 2]]
    );
}

#[test]
fn ebml_lacing_round_trips() {
    // 4 frames of 10, 7, 20 and the rest (4): the first size, then signed
    // differences (-3 and +13) in one-byte form (bias 63).
    let sizes = [10usize, 7, 20, 4];
    let mut p = vec![3, 0x80 | 10, 0x80 | (63 - 3), 0x80 | (63 + 13)];
    let want: Vec<Vec<u8>> = sizes
        .iter()
        .enumerate()
        .map(|(i, n)| vec![i as u8; *n])
        .collect();
    for f in &want {
        p.extend(f);
    }
    assert_eq!(laced(EBML_LACE, &p, None).unwrap(), want);
    // Two-byte forms: a first size of 300 and a difference of -200 (bias 8191).
    let mut p = vec![2, 0x40 | (300 >> 8) as u8, 300u16 as u8];
    let d = (8191 - 200) as u16;
    p.extend([0x40 | (d >> 8) as u8, d as u8]);
    p.extend(vec![1u8; 300]);
    p.extend(vec![2u8; 100]);
    p.extend(vec![3u8; 6]);
    let got = laced(EBML_LACE, &p, None).unwrap();
    assert_eq!(got.iter().map(Vec::len).collect::<Vec<_>>(), [300, 100, 6]);
}

#[test]
fn fixed_lacing_round_trips() {
    let p = [
        vec![3],
        vec![1u8; 4],
        vec![2u8; 4],
        vec![3u8; 4],
        vec![4u8; 4],
    ]
    .concat();
    let got = laced(FIXED, &p, None).unwrap();
    assert_eq!(got, vec![vec![1u8; 4], vec![2; 4], vec![3; 4], vec![4; 4]]);
    // One frame laced is just that frame.
    assert_eq!(laced(FIXED, &[0, 7, 7], None).unwrap(), vec![vec![7, 7]]);
}

#[test]
fn laced_frames_follow_each_other_by_the_default_duration() {
    let p = [vec![2, 1, 1], vec![1u8; 1], vec![2u8; 1], vec![3u8; 1]].concat();
    let head = [info(1_000_000), tracks(&[audio_track(2, Some(20_000_000))])].concat();
    let bytes = file(&[head, cluster(100, &[simple_block(2, 0, XIPH, &p)])]);
    let mut d = Demuxer::new(&bytes).unwrap();
    let ts: Vec<i64> = std::iter::from_fn(|| d.next_frame().unwrap())
        .map(|f| f.timestamp_ns)
        .collect();
    assert_eq!(ts, [100 * MS, 120 * MS, 140 * MS]);
}

#[test]
fn a_laced_block_in_a_block_group_works() {
    let p = [vec![1, 2], vec![5u8; 2], vec![6u8; 3]].concat();
    let head = [info(1_000_000), tracks(&[audio_track(2, None)])].concat();
    let bytes = file(&[head, cluster(0, &[block_group(2, 0, XIPH, &p, &[])])]);
    let mut d = Demuxer::new(&bytes).unwrap();
    let a = d.next_frame().unwrap().unwrap();
    let b = d.next_frame().unwrap().unwrap();
    assert_eq!((a.data, b.data), (&[5u8, 5][..], &[6u8, 6, 6][..]));
    assert!(a.keyframe && b.keyframe);
}

// ----- unknown sizes -----

#[test]
fn a_segment_and_clusters_of_unknown_size_are_read() {
    let head = [info(1_000_000), tracks(&[video_track(1)])].concat();
    let c1 = el_unknown(
        0x1F43B675,
        &[
            uel(0xE7, 0),
            simple_block(1, 0, KEY, b"a"),
            simple_block(1, 10, 0, b"b"),
        ]
        .concat(),
    );
    let c2 = el_unknown(
        0x1F43B675,
        &[uel(0xE7, 500), simple_block(1, 0, KEY, b"c")].concat(),
    );
    let cues_el = cues(&[cue(500, 1, (head.len() + c1.len()) as u64)]);
    let bytes = [
        header("webm"),
        el_unknown(0x18538067, &[head, c1, c2, cues_el].concat()),
    ]
    .concat();
    let mut d = Demuxer::new(&bytes).unwrap();
    assert_eq!(d.cluster_count(), 2);
    let got = frames(&mut d);
    assert_eq!(
        got.iter().map(|f| f.3.clone()).collect::<Vec<_>>(),
        [b"a".to_vec(), b"b".to_vec(), b"c".to_vec()]
    );
    assert_eq!(got[2].1, 500 * MS);
    assert_eq!(d.cues().len(), 1);
    assert!(d.seek(600 * MS, None).is_ok());
    assert_eq!(d.next_frame().unwrap().unwrap().data, b"c");
}

// ----- seeking -----

#[test]
fn seeking_goes_to_the_cluster_a_cue_names() {
    let (bytes, pos) = sample();
    let mut d = Demuxer::new(&bytes).unwrap();
    assert_eq!(d.cues().len(), 3);
    let cue = d.seek(1500 * MS, Some(1)).unwrap();
    assert_eq!(
        cue,
        CuePoint {
            time: 1000,
            track: 1,
            cluster_position: pos[1]
        }
    );
    let got = frames(&mut d);
    assert_eq!(
        got.iter().map(|f| f.3.clone()).collect::<Vec<_>>(),
        [b"v2".to_vec(), b"v3".to_vec()]
    );
    // Back to the start, by a time before the second cluster.
    let cue = d.seek(500 * MS, None).unwrap();
    assert_eq!((cue.time, cue.cluster_position), (0, pos[0]));
    assert_eq!(d.next_frame().unwrap().unwrap().data, b"v0");
    // A time before every cue takes the earliest; a negative one too.
    assert_eq!(d.seek(-5, None).unwrap().time, 0);
    // The track filter: only track 2 has a cue at 0.
    assert_eq!(d.seek(5000 * MS, Some(2)).unwrap().time, 0);
    // Rewinding starts over.
    d.rewind();
    assert_eq!(d.next_frame().unwrap().unwrap().data, b"v0");
}

#[test]
fn seeking_without_cues_says_so() {
    let head = [info(1_000_000), tracks(&[video_track(1)])].concat();
    let bytes = file(&[head, cluster(0, &[simple_block(1, 0, KEY, b"x")])]);
    let mut d = Demuxer::new(&bytes).unwrap();
    assert_eq!(d.seek(0, None), Err(Error::NoCues));
    // A file with cues, asked about a track with none.
    let (bytes, _) = sample();
    let mut d = Demuxer::new(&bytes).unwrap();
    assert_eq!(d.seek(0, Some(9)), Err(Error::NoCues));
}

#[test]
fn a_frame_after_a_seek_counts_again_from_the_cluster() {
    let (bytes, _) = sample();
    let mut d = Demuxer::new(&bytes).unwrap();
    while d.next_frame().unwrap().is_some() {}
    d.seek(0, None).unwrap();
    assert_eq!(frames(&mut d).len(), 6);
}
