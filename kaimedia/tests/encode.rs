//! PNG encoding (G4): a round trip through kaimedia's own decoder, the same
//! bytes twice, RGB for an opaque image, only the chunks that should be there,
//! hostile arguments (each a named error, nothing allocated for the refused
//! ones), and what a 4K screenshot costs.

#[path = "../../testkit/hostile.rs"]
mod hostile;

use hostile::peak_alloc;
use kaimedia::encode::{EncodeError, EncodeLimits, Layout, encode_png};
use kaimedia::{Ceiling, Format, Limits, decode, probe};

const L: EncodeLimits = EncodeLimits::DEFAULT;

/// A picture with edges and gradients: not flat, so the filters have a choice.
fn picture(w: u32, h: u32, alpha: impl Fn(u32, u32) -> u8) -> Vec<u8> {
    let mut v = Vec::with_capacity(w as usize * h as usize * 4);
    for y in 0..h {
        for x in 0..w {
            let stripe = if (x / 7 + y / 5) % 2 == 0 { 40 } else { 200 };
            v.extend_from_slice(&[
                (x * 255 / w.max(1)) as u8,
                (y * 255 / h.max(1)) as u8,
                stripe,
                alpha(x, y),
            ]);
        }
    }
    v
}

fn rgb_of(rgba: &[u8]) -> Vec<u8> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect()
}

/// The chunk names in order, and the IHDR's colour type and bit depth.
fn chunks(png: &[u8]) -> (Vec<String>, u8, u8) {
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    let (mut at, mut names) = (8, Vec::new());
    let (mut color, mut depth) = (255, 255);
    while at < png.len() {
        let len = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
        let name = std::str::from_utf8(&png[at + 4..at + 8])
            .unwrap()
            .to_string();
        if name == "IHDR" {
            depth = png[at + 8 + 8];
            color = png[at + 8 + 9];
        }
        if names.last() != Some(&name) {
            names.push(name);
        }
        at += 12 + len;
    }
    assert_eq!(at, png.len(), "the chunks end where the file does");
    (names, color, depth)
}

#[test]
fn rgba_with_transparency_round_trips_through_the_decoder() {
    let px = picture(37, 23, |x, y| ((x * 7 + y * 13) % 256) as u8);
    let png = encode_png(37, 23, Layout::Rgba8, &px, &L).unwrap();
    let (names, color, depth) = chunks(&png);
    assert_eq!(names, ["IHDR", "sRGB", "IDAT", "IEND"]);
    assert_eq!((color, depth), (6, 8));
    let img = decode(&png, &Limits::DEFAULT).unwrap();
    assert_eq!((img.format, img.width, img.height), (Format::Png, 37, 23));
    assert_eq!(img.frames.len(), 1);
    assert_eq!(img.frames[0].rgba, px);
    let info = probe(&png, &Limits::DEFAULT).unwrap();
    assert_eq!((info.width, info.height), (37, 23));
}

#[test]
fn an_opaque_rgba_image_is_written_as_rgb_and_reads_back_the_same() {
    let px = picture(64, 40, |_, _| 255);
    let png = encode_png(64, 40, Layout::Rgba8, &px, &L).unwrap();
    let (names, color, depth) = chunks(&png);
    assert_eq!(names, ["IHDR", "sRGB", "IDAT", "IEND"]);
    assert_eq!((color, depth), (2, 8), "colour type 2 is RGB");
    assert_eq!(decode(&png, &Limits::DEFAULT).unwrap().frames[0].rgba, px);
    // The same pixels given as RGB make the same file.
    assert_eq!(
        png,
        encode_png(64, 40, Layout::Rgb8, &rgb_of(&px), &L).unwrap()
    );
    // One transparent pixel anywhere keeps the alpha channel.
    for (x, y) in [(0, 0), (63, 39), (31, 20)] {
        let mut px = px.clone();
        px[(y * 64 + x) * 4 + 3] = 254;
        let png = encode_png(64, 40, Layout::Rgba8, &px, &L).unwrap();
        assert_eq!(chunks(&png).1, 6, "a pixel at {x},{y}");
        assert_eq!(decode(&png, &Limits::DEFAULT).unwrap().frames[0].rgba, px);
    }
}

#[test]
fn rgb_input_round_trips_and_decodes_opaque() {
    let rgb = rgb_of(&picture(50, 31, |_, _| 255));
    let png = encode_png(50, 31, Layout::Rgb8, &rgb, &L).unwrap();
    assert_eq!(chunks(&png).1, 2);
    let img = decode(&png, &Limits::DEFAULT).unwrap();
    let back: Vec<u8> = img.frames[0]
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    assert_eq!(back, rgb);
    assert!(
        img.frames[0]
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[3] == 255)
    );
}

#[test]
fn the_same_pixels_give_the_same_bytes() {
    for (w, h, alpha) in [(200, 120, 255u8), (200, 120, 128)] {
        let px = picture(w, h, |_, _| alpha);
        let a = encode_png(w, h, Layout::Rgba8, &px, &L).unwrap();
        let b = encode_png(w, h, Layout::Rgba8, &px.clone(), &L).unwrap();
        assert_eq!(a, b, "alpha {alpha}");
        // On another thread too: nothing but the pixels decides.
        let c = std::thread::spawn(move || encode_png(w, h, Layout::Rgba8, &px, &L).unwrap())
            .join()
            .unwrap();
        assert_eq!(a, c);
    }
}

#[test]
fn only_the_picture_and_its_colour_space_are_in_the_file() {
    let png = encode_png(9, 9, Layout::Rgb8, &[7; 9 * 9 * 3], &L).unwrap();
    let (names, ..) = chunks(&png);
    for forbidden in [
        "tEXt", "zTXt", "iTXt", "tIME", "eXIf", "pHYs", "iCCP", "gAMA", "cHRM", "bKGD",
    ] {
        assert!(
            !names.iter().any(|n| n == forbidden),
            "{forbidden} is in the file"
        );
    }
    assert_eq!(names, ["IHDR", "sRGB", "IDAT", "IEND"]);
    // The sRGB chunk is the perceptual intent (0).
    let at = png.windows(4).position(|w| w == b"sRGB").unwrap();
    assert_eq!(png[at + 4], 0);
}

#[test]
fn edge_sizes_round_trip() {
    for (w, h) in [
        (1, 1),
        (1, 300),
        (300, 1),
        (2, 2),
        (255, 3),
        (256, 5),
        (3, 257),
    ] {
        let px = picture(w, h, |x, y| (x + y) as u8);
        let png = encode_png(w, h, Layout::Rgba8, &px, &L).unwrap();
        let img = decode(&png, &Limits::DEFAULT).unwrap();
        assert_eq!((img.width, img.height), (w, h));
        assert_eq!(img.frames[0].rgba, px, "{w}x{h}");
    }
}

#[test]
fn a_buffer_of_the_wrong_length_is_refused_with_the_length_it_needed() {
    let want = |expected: u64, got: usize| EncodeError::Length {
        expected: Some(expected),
        got,
    };
    assert_eq!(
        encode_png(2, 2, Layout::Rgba8, &[0; 15], &L),
        Err(want(16, 15))
    );
    assert_eq!(
        encode_png(2, 2, Layout::Rgba8, &[0; 17], &L),
        Err(want(16, 17))
    );
    assert_eq!(encode_png(2, 2, Layout::Rgba8, &[], &L), Err(want(16, 0)));
    assert_eq!(
        encode_png(2, 2, Layout::Rgb8, &[0; 16], &L),
        Err(want(12, 16))
    );
    // RGB bytes given as RGBA, and the other way round.
    assert_eq!(
        encode_png(4, 4, Layout::Rgba8, &[0; 4 * 4 * 3], &L),
        Err(want(64, 48))
    );
    assert_eq!(
        encode_png(4, 4, Layout::Rgb8, &[0; 4 * 4 * 4], &L),
        Err(want(48, 64))
    );
    // A size that cannot be counted in a usize, with the ceilings raised past it:
    // checked arithmetic, no panic, no wrap to a small number.
    let huge = EncodeLimits {
        max_side: u32::MAX,
        max_pixels: u64::MAX,
        max_output: usize::MAX,
    };
    let e = encode_png(u32::MAX, u32::MAX, Layout::Rgba8, &[0; 16], &huge).unwrap_err();
    assert!(
        matches!(
            e,
            EncodeError::Length {
                expected: None,
                got: 16
            }
        ),
        "{e:?}"
    );
    let e = encode_png(u32::MAX, 3, Layout::Rgb8, &[0; 16], &huge).unwrap_err();
    assert!(matches!(e, EncodeError::Length { got: 16, .. }), "{e:?}");
}

#[test]
fn zero_sides_and_sides_past_the_ceilings_are_named() {
    assert_eq!(
        encode_png(0, 5, Layout::Rgb8, &[], &L),
        Err(EncodeError::Empty)
    );
    assert_eq!(
        encode_png(5, 0, Layout::Rgb8, &[], &L),
        Err(EncodeError::Empty)
    );
    assert_eq!(
        encode_png(0, 0, Layout::Rgba8, &[0; 4], &L),
        Err(EncodeError::Empty)
    );
    // The sides, one past the ceiling (the buffer is not even looked at).
    let side = Limits::DEFAULT.max_side;
    assert_eq!(
        encode_png(side + 1, 1, Layout::Rgb8, &[], &L),
        Err(EncodeError::TooBig(Ceiling::Side))
    );
    assert_eq!(
        encode_png(1, side + 1, Layout::Rgb8, &[], &L),
        Err(EncodeError::TooBig(Ceiling::Side))
    );
    assert_eq!(
        encode_png(u32::MAX, u32::MAX, Layout::Rgba8, &[], &L),
        Err(EncodeError::TooBig(Ceiling::Side))
    );
    // The pixel count: each side fine, the product past the ceiling.
    assert_eq!(
        encode_png(side, side, Layout::Rgb8, &[], &L),
        Err(EncodeError::TooBig(Ceiling::Pixels))
    );
    let tight = EncodeLimits {
        max_side: 100,
        max_pixels: 400,
        max_output: 1 << 20,
    };
    assert_eq!(
        encode_png(21, 20, Layout::Rgb8, &[], &tight),
        Err(EncodeError::TooBig(Ceiling::Pixels))
    );
    assert!(encode_png(20, 20, Layout::Rgb8, &[0; 20 * 20 * 3], &tight).is_ok());
    assert_eq!(
        encode_png(101, 1, Layout::Rgb8, &[0; 303], &tight),
        Err(EncodeError::TooBig(Ceiling::Side))
    );
    // The ceilings are the decoder's: what is written is read back.
    assert_eq!(L.max_side, Limits::DEFAULT.max_side);
    assert_eq!(L.max_pixels, Limits::DEFAULT.max_pixels);
}

#[test]
fn output_over_the_byte_cap_is_refused_at_the_cap() {
    // Noise does not compress: the PNG is about the size of the pixels.
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    let noise: Vec<u8> = (0..128 * 128 * 4)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect();
    let png = encode_png(128, 128, Layout::Rgba8, &noise, &L).unwrap();
    let n = png.len();
    assert!(n > 128 * 128 * 4 / 2);
    let at = |max_output| EncodeLimits { max_output, ..L };
    assert_eq!(
        encode_png(128, 128, Layout::Rgba8, &noise, &at(n)).unwrap(),
        png
    );
    assert_eq!(
        encode_png(128, 128, Layout::Rgba8, &noise, &at(n - 1)),
        Err(EncodeError::Output(n - 1))
    );
    assert_eq!(
        encode_png(128, 128, Layout::Rgba8, &noise, &at(0)),
        Err(EncodeError::Output(0))
    );
    assert_eq!(
        encode_png(128, 128, Layout::Rgba8, &noise, &at(8)),
        Err(EncodeError::Output(8))
    );
}

#[test]
fn the_errors_say_what_they_are() {
    for e in [
        EncodeError::Empty,
        EncodeError::TooBig(Ceiling::Side),
        EncodeError::Length {
            expected: Some(16),
            got: 15,
        },
        EncodeError::Length {
            expected: None,
            got: 1,
        },
        EncodeError::Output(10),
        EncodeError::Encoder("x".into()),
    ] {
        assert!(!e.to_string().is_empty());
    }
}

#[test]
fn refused_arguments_allocate_nothing() {
    let px = [0u8; 16];
    for (w, h, layout, pixels) in [
        (0, 5, Layout::Rgb8, &px[..0]),
        (u32::MAX, 1, Layout::Rgb8, &px[..]),
        (16385, 1, Layout::Rgb8, &px[..]),
        (16384, 16384, Layout::Rgba8, &px[..]),
        (2, 2, Layout::Rgba8, &px[..15]),
        (2, 2, Layout::Rgb8, &px[..]),
    ] {
        let (r, peak) = peak_alloc(|| encode_png(w, h, layout, pixels, &L));
        assert!(r.is_err());
        assert_eq!(peak, 0, "{w}x{h}");
    }
}

/// A 3840x2160 screenshot: a desktop's flat panels, text-like stripes and a
/// gradient; RGBA8, 33,177,600 bytes.
fn screenshot(opaque: bool) -> Vec<u8> {
    let (w, h) = (3840u32, 2160u32);
    let mut v = Vec::with_capacity(w as usize * h as usize * 4);
    for y in 0..h {
        for x in 0..w {
            let bar = y < 48;
            let text = (y / 20) % 3 == 0 && (x / 6) % 4 != 0 && x > 200 && x < 2000;
            let (r, g, b) = if bar {
                (30, 34, 40)
            } else if text {
                (225, 228, 232)
            } else {
                ((x * 40 / w) as u8 + 20, (y * 60 / h) as u8 + 24, 56)
            };
            v.extend_from_slice(&[r, g, b, if opaque || x != 5 || y != 5 { 255 } else { 0 }]);
        }
    }
    v
}

#[test]
fn a_4k_screenshot_costs() {
    for opaque in [true, false] {
        let px = screenshot(opaque);
        assert_eq!(px.len(), 33_177_600);
        let ((png, peak), _) = (
            peak_alloc(|| encode_png(3840, 2160, Layout::Rgba8, &px, &L)),
            (),
        );
        let png = png.unwrap();
        println!(
            "4K {}: input {} MiB, PNG {} KiB, peak {} KiB ({:.3}x the input)",
            if opaque {
                "opaque (RGB)"
            } else {
                "with alpha (RGBA)"
            },
            px.len() >> 20,
            png.len() >> 10,
            peak >> 10,
            peak as f64 / px.len() as f64,
        );
        // The bound the doc states: the RGB copy of an opaque image (3/4 of the
        // input) and about 1 MiB besides; with alpha, the 1 MiB alone.
        let copy = if opaque { px.len() / 4 * 3 } else { 0 };
        assert!(
            peak >= copy && peak < copy + (2 << 20),
            "the peak is {peak} bytes"
        );
        let img = decode(&png, &Limits::DEFAULT).unwrap();
        assert_eq!(img.frames[0].rgba, px);
    }
}
