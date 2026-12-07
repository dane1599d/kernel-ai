//! Animated PNG: each frame composed onto the whole canvas under every dispose
//! and blend op, with its delay and the loop count; the default image decodes
//! as it did when it was all there was.

mod samples;

use kaimedia::{Format, Image, Limits, decode, probe};
use png::{BlendOp, DisposeOp};
use samples::apng::{Fr, apng, without};

const W: u32 = 8;
const H: u32 = 6;
const OPS: [DisposeOp; 3] = [DisposeOp::None, DisposeOp::Background, DisposeOp::Previous];
const BLENDS: [BlendOp; 2] = [BlendOp::Source, BlendOp::Over];

fn one(bytes: &[u8]) -> Image {
    decode(bytes, &Limits::DEFAULT).unwrap()
}

fn px(image: &Image, frame: usize, x: u32, y: u32) -> [u8; 4] {
    let at = ((y * image.width + x) * 4) as usize;
    image.frames[frame].rgba[at..at + 4].try_into().unwrap()
}

/// The base: the whole canvas, opaque, every pixel its own colour.
fn base(x: u32, y: u32) -> [u8; 4] {
    [
        (x * 30 + 10) as u8,
        (y * 40 + 20) as u8,
        (250 - x * 20 - y * 10) as u8,
        255,
    ]
}

/// The second frame's pixels: translucent, every one different (alpha 60 to
/// 180, never 0 or 255).
fn middle(i: u32, j: u32) -> [u8; 4] {
    [
        (20 + 60 * i) as u8,
        (30 + 50 * j) as u8,
        (200 - 40 * i) as u8,
        (60 + 40 * i) as u8,
    ]
}

/// `src` over an opaque `dst`, by the spec's own words (floating point).
fn over_opaque(src: [u8; 4], dst: [u8; 4]) -> [u8; 4] {
    let a = f64::from(src[3]) / 255.0;
    let mix = |s: u8, d: u8| (f64::from(s) * a + f64::from(d) * (1.0 - a)).round() as u8;
    [
        mix(src[0], dst[0]),
        mix(src[1], dst[1]),
        mix(src[2], dst[2]),
        255,
    ]
}

/// The three frames of one (dispose, blend) pair: the base; `middle` at
/// (2, 1), 4 x 3, with the pair; then 2 x 2 fully transparent pixels over
/// it all at (4, 2), which change nothing, so the third frame is the canvas
/// the middle one left behind.
fn pair(dispose: DisposeOp, blend: BlendOp) -> Vec<u8> {
    apng(
        W,
        H,
        0,
        None,
        &[
            Fr::at(0, 0, W, H, base),
            Fr::at(2, 1, 4, 3, middle).ops(dispose, blend),
            Fr::at(4, 2, 2, 2, |_, _| [9, 9, 9, 0]).ops(DisposeOp::None, BlendOp::Over),
        ],
    )
}

#[test]
fn every_dispose_and_blend_pair_composes_as_the_spec_says() {
    for dispose in OPS {
        for blend in BLENDS {
            let name = format!("{dispose:?} / {blend:?}");
            let image = one(&pair(dispose, blend));
            assert_eq!((image.width, image.height), (W, H), "{name}");
            assert_eq!(image.frames.len(), 3, "{name}");
            for y in 0..H {
                for x in 0..W {
                    let inside = (2..6).contains(&x) && (1..4).contains(&y);
                    let (i, j) = (x.wrapping_sub(2), y.wrapping_sub(1));
                    // Frame 1: the middle frame, blended where it lies.
                    let second = match (inside, blend) {
                        (false, _) => base(x, y),
                        (true, BlendOp::Source) => middle(i, j),
                        (true, BlendOp::Over) => over_opaque(middle(i, j), base(x, y)),
                    };
                    assert_eq!(px(&image, 0, x, y), base(x, y), "{name} frame 0 ({x},{y})");
                    assert_eq!(px(&image, 1, x, y), second, "{name} frame 1 ({x},{y})");
                    // Frame 2: what the middle frame's disposal left.
                    let third = match (inside, dispose) {
                        (false, _) | (true, DisposeOp::Previous) => base(x, y),
                        (true, DisposeOp::Background) => [0, 0, 0, 0],
                        (true, DisposeOp::None) => second,
                    };
                    assert_eq!(px(&image, 2, x, y), third, "{name} frame 2 ({x},{y})");
                }
            }
        }
    }
}

/// The same, with the numbers written out for a few pixels, so the checks
/// above are not only the code agreeing with itself.
#[test]
fn a_few_pixels_are_known_by_value() {
    // (2, 1) of the base is [70, 60, 200, 255]; the middle frame's first pixel
    // is [20, 30, 200, 60].
    assert_eq!(base(2, 1), [70, 60, 200, 255]);
    let source = one(&pair(DisposeOp::None, BlendOp::Source));
    assert_eq!(px(&source, 1, 2, 1), [20, 30, 200, 60]);
    // Over: (20*60 + 70*195) / 255 = 58.2, (30*60 + 60*195) / 255 = 52.9,
    // (200*60 + 200*195) / 255 = 200.
    let over = one(&pair(DisposeOp::None, BlendOp::Over));
    assert_eq!(px(&over, 1, 2, 1), [58, 53, 200, 255]);
    let gone = one(&pair(DisposeOp::Background, BlendOp::Over));
    assert_eq!(px(&gone, 2, 2, 1), [0, 0, 0, 0]);
    assert_eq!(px(&gone, 2, 1, 1), base(1, 1));
}

/// Over a base that is itself translucent: alpha 128 over alpha 128 is alpha
/// 192, and the colour is weighted by what each adds.
#[test]
fn over_a_translucent_base_weights_by_alpha() {
    let bytes = apng(
        2,
        1,
        0,
        None,
        &[
            Fr::at(0, 0, 2, 1, |x, _| {
                if x == 0 {
                    [100, 0, 0, 128]
                } else {
                    [7, 8, 9, 0]
                }
            }),
            Fr::at(0, 0, 2, 1, |_, _| [200, 0, 0, 128]).ops(DisposeOp::None, BlendOp::Over),
        ],
    );
    let image = one(&bytes);
    assert_eq!(px(&image, 1, 0, 0), [167, 0, 0, 192]);
    // Over nothing at all: the pixel as it is.
    assert_eq!(px(&image, 1, 1, 0), [200, 0, 0, 128]);
}

/// A frame that fills a corner, an edge and the whole canvas lands where its
/// offsets say.
#[test]
fn frames_land_at_their_offsets_in_every_corner() {
    let (w, h) = (5u32, 4u32);
    let mut frames = vec![Fr::at(0, 0, w, h, |_, _| [1, 1, 1, 255])];
    for (x, y) in [(0, 0), (3, 0), (0, 2), (3, 2)] {
        let tag = (x * 10 + y + 50) as u8;
        frames.push(Fr::at(x, y, 2, 2, move |i, j| [tag, i as u8, j as u8, 255]));
    }
    let image = one(&apng(w, h, 2, None, &frames));
    for (n, (x, y)) in [(0, 0), (3, 0), (0, 2), (3, 2)].into_iter().enumerate() {
        let tag = (x * 10 + y + 50) as u8;
        let f = n + 1;
        assert_eq!(px(&image, f, x, y), [tag, 0, 0, 255]);
        assert_eq!(px(&image, f, x + 1, y + 1), [tag, 1, 1, 255]);
        // The corner before it is still there.
        if n > 0 {
            let (px_, py_) = [(0, 0), (3, 0), (0, 2), (3, 2)][n - 1];
            assert_eq!(px(&image, f, px_, py_)[0], (px_ * 10 + py_ + 50) as u8);
        }
    }
}

/// Delays: `num / den` seconds in milliseconds, a zero `den` meaning 100, a
/// zero `num` meaning no wait; and the loop count.
#[test]
fn delays_and_the_loop_count_are_given() {
    let sizes = [
        ((5, 0), 50),
        ((0, 0), 0),
        ((1, 3), 333),
        ((2, 3), 667),
        ((37, 1000), 37),
        ((2, 1), 2_000),
        ((1, 65_535), 0),
        ((65_535, 1), 65_535_000),
        ((65_535, 65_535), 1_000),
        ((65_535, 0), 655_350),
    ];
    let frames: Vec<Fr> = sizes
        .iter()
        .map(|&((n, d), _)| Fr::at(0, 0, 1, 1, |_, _| [1, 2, 3, 255]).delay(n, d))
        .collect();
    for plays in [0u32, 1, 7, 0x7FFF_FFFF] {
        let image = one(&apng(1, 1, plays, None, &frames));
        let got: Vec<u32> = image.frames.iter().map(|f| f.delay_ms).collect();
        let want: Vec<u32> = sizes.iter().map(|s| s.1).collect();
        assert_eq!(got, want, "{plays} plays");
        assert_eq!(image.loops, Some(plays));
    }
}

#[test]
fn a_single_frame_is_a_still_with_no_delay() {
    let bytes = apng(W, H, 3, None, &[Fr::at(0, 0, W, H, base).delay(5, 1)]);
    let image = one(&bytes);
    assert_eq!(image.frames.len(), 1);
    assert_eq!(image.frames[0].delay_ms, 0);
    // A still: no loop count either.
    assert_eq!(image.loops, None);
}

#[test]
fn probe_gives_the_frame_count_the_actrl_claims() {
    let bytes = pair(DisposeOp::None, BlendOp::Source);
    let info = probe(&bytes, &Limits::DEFAULT).unwrap();
    assert_eq!(
        (info.format, info.width, info.height, info.frames),
        (Format::Png, W, H, Some(3))
    );
}

/// A default image that is no frame of the animation is skipped: the frames
/// are the animation's, the first of them from the first `fdAT`.
#[test]
fn a_default_image_apart_from_the_animation_is_skipped() {
    let default: Vec<u8> = (0..H)
        .flat_map(|y| (0..W).flat_map(move |x| [200, x as u8, y as u8, 255]))
        .collect();
    let frames = [
        Fr::at(0, 0, W, H, base),
        Fr::at(1, 1, 2, 2, |i, j| [i as u8, j as u8, 99, 255]),
    ];
    let bytes = apng(W, H, 0, Some(&default), &frames);
    let image = one(&bytes);
    assert_eq!(image.frames.len(), 2);
    assert_eq!(px(&image, 0, 3, 3), base(3, 3));
    assert_eq!(px(&image, 1, 1, 1), [0, 0, 99, 255]);
    assert_eq!(px(&image, 1, 0, 0), base(0, 0));
    // Without its `acTL` the same file is a still of the default image, which
    // is what it was before animations were read.
    let still = one(&without(&bytes, b"acTL", 0));
    assert_eq!(still.frames.len(), 1);
    assert_eq!(still.loops, None);
    assert_eq!(still.frames[0].delay_ms, 0);
    assert!(still.frames[0].rgba == default);
}

/// A default image that is also the first frame decodes the same as a still:
/// frame 0 of the animation is the image the still gives.
#[test]
fn the_default_image_that_is_the_first_frame_decodes_as_a_still_does() {
    let frames = [
        Fr::at(0, 0, W, H, base),
        Fr::at(2, 2, 3, 3, middle).ops(DisposeOp::Background, BlendOp::Over),
    ];
    let bytes = apng(W, H, 0, None, &frames);
    let animated = one(&bytes);
    let still = one(&without(&bytes, b"acTL", 0));
    assert_eq!((still.frames.len(), still.loops), (1, None));
    assert!(animated.frames[0].rgba == still.frames[0].rgba);
    assert_eq!(animated.loops, Some(0));
}

/// A plain PNG is untouched: no loop count, one frame, no delay.
#[test]
fn a_plain_png_has_no_loops() {
    for (name, bytes, want) in samples::pngs() {
        let image = one(&bytes);
        assert_eq!(image.loops, None, "{name}");
        assert_eq!(image.frames.len(), 1, "{name}");
        assert!(image.frames[0].rgba == want, "{name}");
    }
}

/// Every colour type an animation can be in widens as a still's does.
#[test]
fn an_animation_in_gray_and_rgb_widens_to_rgba() {
    for (color, samples_per_pixel) in [
        (png::ColorType::Grayscale, 1usize),
        (png::ColorType::GrayscaleAlpha, 2),
        (png::ColorType::Rgb, 3),
    ] {
        let mut out = Vec::new();
        {
            let mut e = png::Encoder::new(&mut out, 2, 2);
            e.set_color(color);
            e.set_depth(png::BitDepth::Eight);
            e.set_animated(2, 1).unwrap();
            let mut w = e.write_header().unwrap();
            let a: Vec<u8> = (0..4 * samples_per_pixel).map(|i| 10 + i as u8).collect();
            w.write_image_data(&a).unwrap();
            w.write_image_data(&a.iter().map(|v| v + 1).collect::<Vec<_>>())
                .unwrap();
            w.finish().unwrap();
        }
        let image = one(&out);
        assert_eq!(image.frames.len(), 2, "{color:?}");
        let want = match samples_per_pixel {
            1 => [10, 10, 10, 255],
            2 => [10, 10, 10, 11],
            _ => [10, 11, 12, 255],
        };
        assert_eq!(px(&image, 0, 0, 0), want, "{color:?}");
        // The second frame is the first with every sample one higher.
        let second = px(&image, 1, 0, 0);
        assert_eq!(
            second[..3],
            [want[0] + 1, want[1] + 1, want[2] + 1],
            "{color:?}"
        );
    }
}

/// `png` counts a row of output for every frame it starts, against a limit
/// sized for a still: a wide animation of many small frames and a narrow one
/// of very many are inside the ceilings and must decode.
#[test]
fn many_frames_decode_under_the_default_ceilings() {
    for (w, h, n) in [
        (1024, 1, 13),
        (1024, 1, 40),
        (256, 2, 64),
        (480, 3, 17),
        (3, 3, 1000),
    ] {
        let frames: Vec<Fr> = (0..n)
            .map(|i| {
                Fr::at(0, 0, w, h, move |x, _| {
                    [i as u8, x as u8, (i >> 8) as u8, 255]
                })
            })
            .collect();
        let bytes = apng(w, h, 0, None, &frames);
        let image = one(&bytes);
        assert_eq!(image.frames.len(), n, "{w}x{h} x {n}");
        assert_eq!(
            px(&image, n - 1, 1, 0)[..2],
            [(n - 1) as u8, 1],
            "{w}x{h} x {n}"
        );
        let info = probe(&bytes, &Limits::DEFAULT).unwrap();
        assert_eq!(info.frames, Some(n as u32));
        // With a default image beside the frames, one more.
        let apart = apng(w, h, 0, Some(&vec![7u8; (w * h * 4) as usize]), &frames);
        assert_eq!(one(&apart).frames.len(), n, "{w}x{h} x {n} apart");
    }
}

/// An interlaced frame narrower than the canvas has its rows a canvas row
/// apart in what `png` hands over; the result is the same as the same frames
/// not interlaced.
#[test]
fn interlaced_frames_narrower_than_the_canvas_compose_as_plain_ones_do() {
    let (w, h) = (11u32, 9u32);
    let frames = [
        Fr::at(0, 0, w, h, |x, y| [(x * 20) as u8, (y * 25) as u8, 90, 255]),
        Fr::at(3, 2, 5, 4, |i, j| [(i * 50) as u8, 7, (j * 60) as u8, 140])
            .ops(DisposeOp::Background, BlendOp::Over),
        Fr::at(1, 5, 7, 3, |i, j| [3, (i * 30 + j) as u8, 200, 255])
            .ops(DisposeOp::Previous, BlendOp::Source),
        Fr::at(10, 8, 1, 1, |_, _| [250, 251, 252, 253]),
        Fr::at(8, 0, 3, 9, |i, j| [(j * 20) as u8, (i * 80) as u8, 5, 90])
            .ops(DisposeOp::None, BlendOp::Over),
    ];
    let hand = one(&samples::apng::interlaced(w, h, &frames));
    let plain = one(&apng(w, h, 0, None, &frames));
    assert_eq!(hand.frames.len(), 5);
    for (n, (a, b)) in hand.frames.iter().zip(&plain.frames).enumerate() {
        assert!(a.rgba == b.rgba, "frame {n} differs from the plain one");
    }
    // And the narrow frame is where it should be, not scrambled.
    assert_eq!(px(&hand, 1, 7, 5)[..3], px(&plain, 1, 7, 5)[..3]);
}

/// Palette with `tRNS`, and 16-bit samples, in animations whose later frames
/// are blended over.
#[test]
fn palette_and_sixteen_bit_animations_blend_as_rgba8() {
    let mut out = Vec::new();
    {
        let mut e = png::Encoder::new(&mut out, 4, 2);
        e.set_color(png::ColorType::Indexed);
        e.set_depth(png::BitDepth::Eight);
        e.set_palette(vec![255, 0, 0, 0, 255, 0, 0, 0, 255, 10, 20, 30]);
        e.set_trns(vec![255, 128, 0, 255]);
        e.set_animated(2, 1).unwrap();
        let mut w = e.write_header().unwrap();
        w.write_image_data(&[0; 8]).unwrap();
        w.set_frame_dimension(2, 1).unwrap();
        w.set_frame_position(1, 0).unwrap();
        w.set_blend_op(BlendOp::Over).unwrap();
        w.write_image_data(&[1, 2]).unwrap();
        w.finish().unwrap();
    }
    let image = one(&out);
    assert_eq!(px(&image, 0, 0, 0), [255, 0, 0, 255]);
    // Green at 128 over red; blue at 0 leaves the red.
    assert_eq!(px(&image, 1, 1, 0), [127, 128, 0, 255]);
    assert_eq!(px(&image, 1, 2, 0), [255, 0, 0, 255]);
    assert_eq!(px(&image, 1, 3, 0), [255, 0, 0, 255]);

    let mut out = Vec::new();
    {
        let mut e = png::Encoder::new(&mut out, 2, 1);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Sixteen);
        e.set_animated(2, 1).unwrap();
        let mut w = e.write_header().unwrap();
        let px16 = |r: u16, g: u16, b: u16, a: u16| {
            [r, g, b, a]
                .iter()
                .flat_map(|v| v.to_be_bytes())
                .collect::<Vec<u8>>()
        };
        let mut first = px16(0x6400, 0, 0, 0xFFFF);
        first.extend(px16(0x1234, 0x5678, 0x9ABC, 0xFFFF));
        w.write_image_data(&first).unwrap();
        w.set_frame_dimension(1, 1).unwrap();
        w.set_blend_op(BlendOp::Over).unwrap();
        w.write_image_data(&px16(0xC800, 0, 0, 0x8000)).unwrap();
        w.finish().unwrap();
    }
    let image = one(&out);
    assert_eq!(px(&image, 0, 0, 0), [100, 0, 0, 255]);
    assert_eq!(px(&image, 0, 1, 0), [0x12, 0x56, 0x9A, 255]);
    assert_eq!(px(&image, 1, 0, 0), [150, 0, 0, 255]);
    assert_eq!(px(&image, 1, 1, 0), [0x12, 0x56, 0x9A, 255]);
}
