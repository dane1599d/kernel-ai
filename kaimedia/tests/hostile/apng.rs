//! Animated PNG: `fcTL` and `acTL` fields that lie, frames out of order, more
//! or fewer than claimed, and the budget and allocation of a composed
//! animation. Every file goes through `body`, so each also meets the fuzz
//! body and the ceilings.

use super::crafted::*;
use super::hostile;
use super::samples;
use kaimedia::{Ceiling, Error, Format, Image, Limits, decode};
use png::{BlendOp, DisposeOp};
use samples::apng::*;

const W: u32 = 8;
const H: u32 = 6;

fn colour(x: u32, y: u32) -> [u8; 4] {
    [(x * 30) as u8, (y * 40) as u8, 77, 255]
}

/// Three frames: the whole canvas, then 4 x 3 at (2, 1), then 2 x 2 at (4, 2).
/// The `fcTL`s are chunks 0, 1 and 2, the first before the `IDAT`.
fn three() -> Vec<u8> {
    apng(
        W,
        H,
        2,
        None,
        &[
            Fr::at(0, 0, W, H, colour),
            Fr::at(2, 1, 4, 3, |i, j| [i as u8, j as u8, 5, 200]).delay(1, 4),
            Fr::at(4, 2, 2, 2, |i, j| [9, i as u8, j as u8, 255]).delay(3, 10),
        ],
    )
}

fn fctl(n: usize, edit: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    edited(&three(), b"fcTL", n, edit)
}

fn is_bad_png(name: &str, bytes: &[u8]) {
    refused(name, bytes, Format::Png);
}

#[test]
fn an_fctl_that_runs_outside_the_canvas_is_refused() {
    // Frames 1 and 2 are 4 x 3 at (2, 1) and 2 x 2 at (4, 2) on 8 x 6.
    type Edit = (&'static str, fn(&mut Vec<u8>));
    let edits: [Edit; 12] = [
        ("x past the edge", |b| put32(b, X, W - 1)),
        ("x at the width", |b| put32(b, X, W)),
        ("x at u32::MAX", |b| put32(b, X, u32::MAX)),
        ("y past the edge", |b| put32(b, Y, H - 1)),
        ("y at the height", |b| put32(b, Y, H)),
        ("y at u32::MAX", |b| put32(b, Y, u32::MAX)),
        ("width past the canvas", |b| put32(b, WIDTH, W + 1)),
        ("width u32::MAX", |b| put32(b, WIDTH, u32::MAX)),
        ("height u32::MAX", |b| put32(b, HEIGHT, u32::MAX)),
        ("no width", |b| put32(b, WIDTH, 0)),
        ("no height", |b| put32(b, HEIGHT, 0)),
        ("offset and width wrap u32", |b| {
            put32(b, X, u32::MAX - 1);
            put32(b, WIDTH, 4);
        }),
    ];
    for n in [1, 2] {
        for (what, edit) in &edits {
            // The edit must also change the frame: set a field the frame had.
            is_bad_png(&format!("fcTL {n}: {what}"), &fctl(n, edit));
        }
    }
    // The default image's own `fcTL` must be the whole canvas at the origin.
    for (what, edit) in &edits[..9] {
        is_bad_png(&format!("fcTL 0: {what}"), &fctl(0, edit));
    }
    is_bad_png("fcTL 0 at (1, 0)", &fctl(0, |b| put32(b, X, 1)));
    is_bad_png("fcTL 0 narrower", &fctl(0, |b| put32(b, WIDTH, W - 1)));
}

#[test]
fn an_fctl_that_lies_about_the_size_of_its_data_is_refused_or_cropped() {
    // A frame whose `fcTL` says more or less than its `fdAT` holds: never a
    // panic, and a decode keeps the canvas it was given.
    for (w, h) in [(1, 1), (2, 3), (3, 3), (4, 2), (4, 4), (5, 3), (8, 6)] {
        let bytes = fctl(1, |b| {
            put32(b, WIDTH, w);
            put32(b, HEIGHT, h);
            put32(b, X, 0);
            put32(b, Y, 0);
        });
        let name = format!("frame 1 told {w}x{h}");
        match body(&name, &bytes) {
            Ok(image) => assert_eq!((image.width, image.height), (W, H), "{name}"),
            Err(Error::Bad(Format::Png, _)) => {}
            Err(other) => panic!("{name}: {other:?}"),
        }
    }
}

#[test]
fn an_fctl_with_an_unknown_op_is_refused() {
    for (at, what) in [(24, "dispose"), (25, "blend")] {
        for v in [3u8, 4, 128, 255] {
            is_bad_png(&format!("{what} op {v}"), &fctl(1, |b| b[at] = v));
        }
    }
}

fn delays(bytes: &[u8], name: &str) -> Vec<u32> {
    let image = body(name, bytes).unwrap_or_else(|e| panic!("{name}: {e:?}"));
    image.frames.iter().map(|f| f.delay_ms).collect()
}

#[test]
fn a_delay_of_any_numerator_and_denominator_is_a_time_and_never_a_fault() {
    // frame 1 is the one edited; frames 0 and 2 keep 100 ms and 300 ms.
    let cases: [(u16, u16, u32); 9] = [
        (1, 0, 10),
        (0, 0, 0),
        (255, 0, 2_550),
        (1, 65_535, 0),
        (65_535, 65_535, 1_000),
        (65_535, 1, 65_535_000),
        (65_535, 0, 655_350),
        (1, 1, 1_000),
        (32_768, 65_535, 500),
    ];
    for (num, den, ms) in cases {
        let bytes = fctl(1, |b| {
            put16(b, DELAY_NUM, num);
            put16(b, DELAY_DEN, den);
        });
        assert_eq!(
            delays(&bytes, &format!("delay {num}/{den}")),
            [100, ms, 300],
            "{num}/{den}"
        );
    }
}

#[test]
fn sequence_numbers_out_of_order_or_repeated_are_refused() {
    // The numbers run through every chunk that has one: `fcTL` 0, 1 and 2
    // are 0, 1 and 3, and the `fdAT`s between them 2 and 4.
    let edits: [(&str, usize, u32); 9] = [
        ("repeated 0", 1, 0),
        ("repeated 1", 2, 1),
        ("repeated 2", 2, 2),
        ("skipped to 2 at the first", 1, 2),
        ("skipped to 5", 2, 5),
        ("far on", 1, 1_000),
        ("u32::MAX", 1, u32::MAX),
        ("u32::MAX at the last", 2, u32::MAX),
        ("backwards", 2, 0),
    ];
    for (what, n, seq) in edits {
        is_bad_png(
            &format!("fcTL seq {what}"),
            &fctl(n, |b| put32(b, SEQ, seq)),
        );
    }
    // The first must be 0.
    is_bad_png("first fcTL not 0", &fctl(0, |b| put32(b, SEQ, 1)));
    // The two swapped.
    let swapped = edited(&fctl(1, |b| put32(b, SEQ, 3)), b"fcTL", 2, |b| {
        put32(b, SEQ, 1)
    });
    is_bad_png("fcTL 1 and 2 swapped", &swapped);
    // `fdAT`'s own numbers are 2 and 4.
    let fdat = |n: usize, seq: u32| edited(&three(), b"fdAT", n, |b| put32(b, 0, seq));
    for (n, seq) in [
        (0, 0),
        (0, 1),
        (0, 9),
        (0, u32::MAX),
        (1, 1),
        (1, 2),
        (1, 9),
    ] {
        is_bad_png(&format!("fdAT {n} numbered {seq}"), &fdat(n, seq));
    }
}

fn actl(bytes: &[u8], frames: u32, plays: u32) -> Vec<u8> {
    edited(bytes, b"acTL", 0, |b| {
        put32(b, 0, frames);
        put32(b, 4, plays);
    })
}

#[test]
fn more_frames_than_the_actl_claims_are_not_read() {
    let all = decode(&three(), &Limits::DEFAULT).unwrap();
    for claim in [1, 2] {
        let image = body(&format!("acTL {claim}"), &actl(&three(), claim, 0)).unwrap();
        assert_eq!(image.frames.len(), claim as usize);
        // Each of them is the frame the whole file has there.
        for (n, f) in image.frames.iter().enumerate() {
            assert!(f.rgba == all.frames[n].rgba, "claim {claim} frame {n}");
        }
    }
}

#[test]
fn fewer_frames_than_the_actl_claims_are_refused() {
    for claim in [4, 5, 16] {
        is_bad_png(&format!("acTL {claim}"), &actl(&three(), claim, 0));
    }
}

#[test]
fn an_actl_that_claims_past_the_frame_ceiling_is_too_big_before_any_frame() {
    // LIMITS holds 16 frames.
    for claim in [17, 1_000, 0x7FFF_FFFF] {
        refused_big(
            &format!("acTL {claim}"),
            &actl(&three(), claim, 0),
            &LIMITS,
            Ceiling::Frames,
        );
    }
}

#[test]
fn an_actl_png_does_not_read_is_a_still_of_the_default_image() {
    // Zero frames, and past 2^31 - 1: `png` ignores the chunk.
    for claim in [0, 0x8000_0000, u32::MAX] {
        let image = body(&format!("acTL {claim}"), &actl(&three(), claim, 0)).unwrap();
        assert_eq!(image.frames.len(), 1, "{claim}");
        assert_eq!(image.loops, None, "{claim}");
        assert_eq!(image.frames[0].delay_ms, 0);
    }
    // A loop count past 2^31 - 1 is ignored the same way.
    let image = body("plays past 2^31", &actl(&three(), 3, 0x8000_0000)).unwrap();
    assert_eq!((image.frames.len(), image.loops), (1, None));
}

#[test]
fn a_frame_count_at_the_ceiling_decodes_and_one_over_does_not() {
    let frames = |n: usize| -> Vec<Fr> {
        (0..n)
            .map(|i| Fr::at(0, 0, 2, 2, move |_, _| [i as u8, 0, 0, 255]))
            .collect()
    };
    let at = body("16 frames", &apng(2, 2, 0, None, &frames(16))).unwrap();
    assert_eq!(at.frames.len(), 16);
    refused_big(
        "17 frames",
        &apng(2, 2, 0, None, &frames(17)),
        &LIMITS,
        Ceiling::Frames,
    );
}

/// A dispose of "previous" on the first frame has nothing to go back to: it is
/// "background", which clears what the frame drew.
#[test]
fn dispose_previous_on_the_first_frame_is_dispose_background() {
    let default: Vec<u8> = (0..H)
        .flat_map(|y| (0..W).flat_map(move |x| colour(x, y)))
        .collect();
    let build = |first: DisposeOp| {
        apng(
            W,
            H,
            0,
            Some(&default),
            &[
                Fr::at(0, 0, W, H, colour).ops(first, BlendOp::Source),
                Fr::at(1, 1, 2, 2, |_, _| [250, 1, 2, 255]),
            ],
        )
    };
    let prev = body("previous first", &build(DisposeOp::Previous)).unwrap();
    let back = body("background first", &build(DisposeOp::Background)).unwrap();
    assert!(prev == back);
    // The second frame is its 2 x 2 on a cleared canvas.
    let at = |x: usize, y: usize| prev.frames[1].rgba[(y * W as usize + x) * 4..][..4].to_vec();
    assert_eq!(at(1, 1), [250, 1, 2, 255]);
    assert_eq!(at(0, 0), [0, 0, 0, 0]);
    assert_eq!(at(5, 5), [0, 0, 0, 0]);
    // Whereas "none" keeps the first frame under it.
    let none = body("none first", &build(DisposeOp::None)).unwrap();
    assert_eq!(none.frames[1].rgba[..4], colour(0, 0));
}

/// A later "previous" goes back to the canvas before its frame, however many
/// frames follow, and the one saved copy is reused.
#[test]
fn dispose_previous_returns_to_the_canvas_before_each_frame() {
    let spot = |v: u8| Fr::at(1, 1, 1, 1, move |_, _| [v, v, v, 255]);
    let bytes = apng(
        4,
        4,
        0,
        None,
        &[
            Fr::at(0, 0, 4, 4, |_, _| [1, 2, 3, 255]),
            spot(10).ops(DisposeOp::Previous, BlendOp::Source),
            spot(20).ops(DisposeOp::Previous, BlendOp::Source),
            spot(30).ops(DisposeOp::None, BlendOp::Source),
            spot(40).ops(DisposeOp::Previous, BlendOp::Over),
            Fr::at(3, 3, 1, 1, |_, _| [0, 0, 0, 0]).ops(DisposeOp::None, BlendOp::Over),
        ],
    );
    let image = body("previous chain", &bytes).unwrap();
    let mid = |f: usize| image.frames[f].rgba[(4 + 1) * 4..][..4].to_vec();
    assert_eq!(
        (0..6).map(mid).collect::<Vec<_>>(),
        [
            vec![1, 2, 3, 255],
            vec![10, 10, 10, 255],
            vec![20, 20, 20, 255],
            vec![30, 30, 30, 255],
            vec![40, 40, 40, 255],
            // 40 went back to what 30 left.
            vec![30, 30, 30, 255],
        ]
    );
}

/// The least `max_bytes` a file decodes under: as the budget counts them, the
/// scratch, the raw frame, the canvas, the saved copy and every frame out.
fn least(bytes: &[u8]) -> u64 {
    let ok = |max_bytes: u64| {
        let limits = Limits {
            max_bytes,
            ..LIMITS
        };
        decode(bytes, &limits).is_ok()
    };
    let (mut lo, mut hi) = (0u64, 8 << 20);
    assert!(ok(hi));
    while lo + 1 < hi {
        let mid = (lo + hi) / 2;
        if ok(mid) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    hi
}

fn tiles(n: usize, dispose: DisposeOp) -> Vec<u8> {
    let frames: Vec<Fr> = (0..n)
        .map(|i| {
            Fr::at(0, 0, 32, 16, move |x, _| [i as u8, x as u8, 0, 255])
                .ops(dispose, BlendOp::Source)
        })
        .collect();
    apng(32, 16, 0, None, &frames)
}

#[test]
fn the_canvas_and_the_saved_copy_and_each_frame_count_toward_the_budget() {
    let canvas = 32 * 16 * 4u64;
    // A frame more costs a canvas, and so does the saved copy, once.
    let two = least(&tiles(2, DisposeOp::None));
    let three = least(&tiles(3, DisposeOp::None));
    // (and the row `png` counts for it, 4 samples and a filter byte).
    let row = 4 * 32 + 1;
    assert_eq!(three - two, canvas + row);
    let saved = least(&tiles(3, DisposeOp::Previous));
    assert_eq!(saved - three, canvas);
    let more = least(&tiles(4, DisposeOp::Previous));
    assert_eq!(more - saved, canvas + row, "the copy is made once");
    // "Previous" on the first frame saves nothing: it is "background" there.
    let first_only = {
        let mut frames: Vec<Fr> = (0..3)
            .map(|i| Fr::at(0, 0, 32, 16, move |x, _| [i as u8, x as u8, 0, 255]))
            .collect();
        frames[0].dispose = DisposeOp::Previous;
        least(&apng(32, 16, 0, None, &frames))
    };
    assert_eq!(first_only, three);
    // Under the least, the refusal is the byte ceiling, not a fault.
    let limits = Limits {
        max_bytes: three - 1,
        ..LIMITS
    };
    assert_eq!(
        decode(&tiles(3, DisposeOp::None), &limits).map(|i| i.frames.len()),
        Err(Error::TooBig(Ceiling::Bytes))
    );
}

/// The most live bytes a decode of `bytes` held at once, counted on this
/// thread only, and the image.
fn peak(bytes: &[u8]) -> (Image, usize) {
    let (got, peak) = hostile::peak_alloc(|| decode(bytes, &LIMITS));
    (got.expect("decodes"), peak)
}

#[test]
fn an_animation_holds_its_frames_and_a_few_canvases_and_no_more() {
    let (w, h, n) = (64u32, 48u32, 12usize);
    let canvas = (w * h * 4) as usize;
    let frames: Vec<Fr> = (0..n)
        .map(|i| {
            Fr::at(i as u32, 0, w - i as u32, h, move |x, y| {
                [x as u8, y as u8, i as u8, 128]
            })
            .ops(DisposeOp::Previous, BlendOp::Over)
        })
        .collect();
    let first = Fr::at(0, 0, w, h, |x, y| [x as u8, y as u8, 0, 255]);
    let mut all = vec![first];
    all.extend(frames.into_iter().skip(1));
    let (image, held) = peak(&apng(w, h, 0, None, &all));
    assert_eq!(image.frames.len(), n);
    // The frames out, the raw frame, the canvas and the saved copy, and the
    // decoder's own few KiB.
    assert!(held >= n * canvas, "{held} bytes");
    assert!(held <= (n + 3) * canvas + (64 << 10), "{held} bytes held");
}

#[test]
fn a_lie_about_the_frame_count_costs_only_the_frames_that_are_there() {
    // 16 claimed, 3 there, on a canvas big enough that a canvas for each
    // claimed frame would show: refused, with no more held than the three
    // decoded and the canvases beside them.
    let (w, h) = (128u32, 96u32);
    let frames: Vec<Fr> = (0..3)
        .map(|i| Fr::at(0, 0, w, h, move |x, y| [i, x as u8, y as u8, 255]))
        .collect();
    let bytes = actl(&apng(w, h, 0, None, &frames), 16, 0);
    let canvas = (w * h * 4) as usize;
    let (got, held) = hostile::peak_alloc(|| decode(&bytes, &LIMITS));
    assert!(matches!(got, Err(Error::Bad(Format::Png, _))));
    assert!(held >= 3 * canvas, "{held}");
    // The three frames out, the raw frame and the canvas, and `png`'s own
    // buffers; 16 frames' worth would be over 16 canvases.
    assert!(held <= (3 + 2) * canvas + (192 << 10), "{held}");
}

/// `png` buffers an `eXIf` wherever it is, against the same limit that has a
/// row for each claimed frame: that room is charged to the budget, so a big
/// `eXIf` after the first frame is refused, and nothing is held past it.
#[test]
fn an_exif_between_frames_cannot_use_the_room_for_frame_rows() {
    let (w, h) = (4096u32, 1u32);
    let frames: Vec<Fr> = (0..2)
        .map(|i| Fr::at(0, 0, w, h, move |x, _| [i, x as u8, 0, 255]))
        .collect();
    let good = apng(w, h, 0, None, &frames);
    // 1000 frames claimed, two there, and 12 MiB of `eXIf` after the first.
    let mut all = chunks(&good);
    let at = all.iter().position(|c| &c.0 == b"IDAT").unwrap();
    let mut last = at;
    while &all[last + 1].0 == b"IDAT" {
        last += 1;
    }
    all.insert(last + 1, (*b"eXIf", vec![7u8; 12 << 20]));
    let bytes = actl(&join(&all), 1000, 0);
    let limits = Limits {
        max_input: 64 << 20,
        max_side: 16_384,
        max_pixels: 1 << 24,
        max_frames: 1_000,
        max_bytes: 10 << 20,
    };
    let (got, held) = hostile::peak_alloc(|| decode(&bytes, &limits));
    assert!(got.is_err(), "decoded");
    // The input's own 12 MiB is not the decoder's; what it made stays in the
    // budget.
    assert!(
        held <= limits.max_bytes as usize + (1 << 20),
        "{held} bytes held"
    );
}
