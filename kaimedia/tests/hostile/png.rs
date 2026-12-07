//! PNG: hand-built chunks, headers, cuts and floods (see `crafted`).

use super::crafted::*;
use super::samples;
use kaimedia::{Ceiling, Format, decode};

pub const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
const IDAT: [u8; 9] = [0x78, 0x9C, 0x63, 0, 0, 0, 1, 0, 1];

fn png_header(w: u32, h: u32, depth: u8, colour: u8, interlace: u8) -> Vec<u8> {
    let mut out = PNG_MAGIC.to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[depth, colour, 0, 0, interlace]);
    samples::png_chunk(&mut out, b"IHDR", &ihdr);
    out
}

/// A PNG of `w` x `h` RGBA8 whose image data is too short for it.
fn png_short(w: u32, h: u32) -> Vec<u8> {
    let mut bytes = png_header(w, h, 8, 6, 0);
    samples::png_chunk(&mut bytes, b"IDAT", &IDAT);
    samples::png_chunk(&mut bytes, b"IEND", &[]);
    bytes
}

/// The first sample PNG, and where its first chunk after IHDR starts.
fn png_sample() -> (Vec<u8>, usize) {
    (samples::pngs().remove(0).1, 8 + 12 + 13)
}

#[test]
fn a_png_of_no_size_is_refused() {
    for (w, h) in [(0, 0), (0, 8), (8, 0)] {
        refused(&format!("png {w}x{h}"), &png_short(w, h), Format::Png);
    }
}

#[test]
fn a_png_header_that_cannot_be_right_is_refused() {
    // Every depth and colour type, valid together or not, and both interlaces:
    // the image data is too short for all of them.
    for depth in [0, 1, 2, 4, 8, 16, 17, 255] {
        for colour in [0, 1, 2, 3, 4, 5, 6, 7, 255] {
            for interlace in [0, 1, 2] {
                let mut bytes = png_header(8, 8, depth, colour, interlace);
                samples::png_chunk(&mut bytes, b"IDAT", &IDAT);
                samples::png_chunk(&mut bytes, b"IEND", &[]);
                refused(
                    &format!("png {depth}/{colour}/{interlace}"),
                    &bytes,
                    Format::Png,
                );
            }
        }
    }
}

#[test]
fn a_png_chunk_that_lies_about_its_length_is_refused() {
    let (good, first) = png_sample();
    for length in [0u32, 1, 12, 0x7FFF_FFFF, 0x8000_0000, 0xFFFF_FFFF] {
        let mut bytes = good.clone();
        bytes[first..first + 4].copy_from_slice(&length.to_be_bytes());
        refused(&format!("png chunk length {length}"), &bytes, Format::Png);
    }
    // IHDR's own length.
    for length in [0u32, 12, 14, 0xFFFF_FFFF] {
        let mut bytes = good.clone();
        bytes[8..12].copy_from_slice(&length.to_be_bytes());
        refused(&format!("png IHDR length {length}"), &bytes, Format::Png);
    }
}

#[test]
fn a_png_cut_inside_each_chunk_is_refused() {
    let (good, _) = png_sample();
    // Walk the chunks and cut inside the length, the name, the body and the CRC.
    let mut at = 8;
    while at + 12 <= good.len() {
        let length = u32::from_be_bytes(good[at..at + 4].try_into().unwrap()) as usize;
        let iend = &good[at + 4..at + 8] == b"IEND";
        for inside in [1, 3, 5, 8, 8 + length / 2, 8 + length, 10 + length] {
            let cut = at + inside;
            let name = format!("png cut at {cut}");
            match iend {
                // IEND closes a file whose pixels are all there: once its
                // length and name are in, what is cut off is only its CRC.
                true if cut < good.len() => {
                    let decodes = settles(&name, &good[..cut], Format::Png, 64, 48);
                    assert_eq!(decodes, inside >= 8, "{name}");
                }
                true => {}
                false => refused(&name, &good[..cut], Format::Png),
            }
        }
        at += 12 + length;
    }
}

#[test]
fn a_png_with_a_bad_palette_or_no_image_data_is_refused() {
    // Indexed colour with no PLTE, with an empty one and with 257 entries.
    for entries in [None, Some(0usize), Some(257), Some(1)] {
        let mut bytes = png_header(8, 8, 8, 3, 0);
        if let Some(n) = entries {
            samples::png_chunk(&mut bytes, b"PLTE", &vec![7u8; n * 3]);
        }
        samples::png_chunk(&mut bytes, b"IDAT", &IDAT);
        samples::png_chunk(&mut bytes, b"IEND", &[]);
        refused(&format!("png palette {entries:?}"), &bytes, Format::Png);
    }
    // No IDAT at all, then IDAT of nothing, then of garbage.
    for idat in [None, Some(vec![]), Some(vec![0xFF; 64])] {
        let mut bytes = png_header(8, 8, 8, 6, 0);
        if let Some(body) = &idat {
            samples::png_chunk(&mut bytes, b"IDAT", body);
        }
        samples::png_chunk(&mut bytes, b"IEND", &[]);
        refused("png without image data", &bytes, Format::Png);
    }
}

/// `count` chunks named `name` with no body, after IHDR of the sample PNG.
fn png_flooded(count: usize, name: &[u8; 4]) -> Vec<u8> {
    let (good, first) = png_sample();
    let mut bytes = good[..first].to_vec();
    for _ in 0..count {
        samples::png_chunk(&mut bytes, name, &[]);
    }
    bytes.extend_from_slice(&good[first..]);
    bytes
}

#[test]
fn a_flood_of_png_chunks_is_walked_in_bounds() {
    let (good, _) = png_sample();
    let canvas = decode(&good, &LIMITS).expect("the sample decodes");
    // As many empty chunks as the input ceiling lets in (12 bytes each).
    let count = (LIMITS.max_input - good.len()) / 12;
    let started = std::time::Instant::now();
    // Ancillary and private chunks are skipped: the walk gets through every
    // one of them to the same image.
    for name in [b"tEXt", b"prVt", b"zTXt"] {
        let flooded = png_flooded(count, name);
        assert!(flooded.len() <= LIMITS.max_input);
        let name = format!("png {count} x {}", String::from_utf8_lossy(name));
        let image = body(&name, &flooded).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert_eq!(image, canvas, "{name}");
    }
    // An unknown critical chunk is refused, however many.
    refused(
        "png critical flood",
        &png_flooded(count, b"ABCD"),
        Format::Png,
    );
    // One more chunk than the input ceiling lets in: refused before any parse.
    let over = png_flooded(count + 1_000, b"tEXt");
    assert!(over.len() > LIMITS.max_input);
    refused_big(
        "png flood past the input ceiling",
        &over,
        &LIMITS,
        Ceiling::Input,
    );
    assert!(
        started.elapsed().as_secs() < 3,
        "the floods took {:?}",
        started.elapsed()
    );
}

#[test]
fn a_png_whose_image_data_is_in_one_byte_chunks_decodes_as_it_does_whole() {
    let (good, first) = png_sample();
    let whole = decode(&good, &LIMITS).expect("the sample decodes");
    // Every IDAT of the sample split into chunks of 1, 7 and 255 bytes.
    for piece in [1usize, 7, 255] {
        let mut bytes = good[..first].to_vec();
        let mut at = first;
        while at + 12 <= good.len() {
            let length = u32::from_be_bytes(good[at..at + 4].try_into().unwrap()) as usize;
            let name: [u8; 4] = good[at + 4..at + 8].try_into().unwrap();
            let data = &good[at + 8..at + 8 + length];
            if &name == b"IDAT" {
                for part in data.chunks(piece) {
                    samples::png_chunk(&mut bytes, b"IDAT", part);
                }
            } else {
                samples::png_chunk(&mut bytes, &name, data);
            }
            at += 12 + length;
        }
        let image = body(&format!("png idat in {piece}s"), &bytes).expect("split IDAT decodes");
        assert_eq!(image, whole, "IDAT in chunks of {piece}");
    }
}

/// A 1024 x 1024 RGBA8 PNG of zeros carrying an `iCCP` profile of `profile`
/// zero bytes (a zlib stream of about 1 KB per MiB).
fn png_with_profile(profile: usize) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut info = png::Info::with_size(1024, 1024);
        info.color_type = png::ColorType::Rgba;
        info.bit_depth = png::BitDepth::Eight;
        info.icc_profile = Some(vec![0u8; profile].into());
        let mut writer = png::Encoder::with_info(&mut out, info)
            .unwrap()
            .write_header()
            .unwrap();
        writer
            .write_image_data(&vec![0u8; 1024 * 1024 * 4])
            .unwrap();
    }
    out
}

/// H9-15: a colour profile that inflates to the size of the budget, which
/// nothing here reads, is not inflated: the decode holds the image and the
/// scratch it was charged for, not a second `max_bytes` beside them.
#[test]
fn a_colour_profile_bomb_stays_inside_the_budget() {
    let bytes = png_with_profile(7 << 20);
    assert!(bytes.len() < 64 << 10, "{} bytes", bytes.len());
    let image = body("png icc bomb", &bytes).expect("the image itself is fine");
    assert_eq!((image.width, image.height), (1024, 1024));
}

/// H9-15: reading only the header does not inflate the profile either.
#[test]
fn probing_a_colour_profile_bomb_allocates_little() {
    let bytes = png_with_profile(7 << 20);
    let (info, peak) = super::hostile::peak_alloc(|| kaimedia::probe(&bytes, &LIMITS));
    assert_eq!(info.map(|i| (i.width, i.height)), Ok((1024, 1024)));
    assert!(peak <= (2 << 20), "{peak} bytes allocated by probe");
}

/// A 16 x 16 RGBA8 PNG with an `eXIf` chunk of `exif` bytes before its data.
fn png_with_exif(exif: usize) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut info = png::Info::with_size(16, 16);
        info.color_type = png::ColorType::Rgba;
        info.bit_depth = png::BitDepth::Eight;
        info.exif_metadata = Some(vec![7u8; exif].into());
        let mut writer = png::Encoder::with_info(&mut out, info)
            .unwrap()
            .write_header()
            .unwrap();
        writer.write_image_data(&[0u8; 16 * 16 * 4]).unwrap();
    }
    out
}

/// `png` cannot skip `eXIf`: its buffer doubles, so the allowance counts twice
/// the chunk, and a camera's 40 KB of it on a small image still decodes.
#[test]
fn a_png_with_a_large_exif_chunk_decodes_and_probes() {
    let bytes = png_with_exif(40 << 10);
    let limits = kaimedia::Limits::DEFAULT;
    let image = decode(&bytes, &limits).expect("decodes");
    assert_eq!((image.width, image.height), (16, 16));
    let info = kaimedia::probe(&bytes, &limits).expect("probes");
    assert_eq!((info.width, info.height), (16, 16));
}

/// An `eXIf` chunk larger than the budget is refused as too big.
#[test]
fn an_exif_chunk_past_the_budget_is_too_big() {
    let bytes = png_with_exif(40 << 10);
    let tight = kaimedia::Limits {
        max_bytes: 32 << 10,
        ..LIMITS
    };
    assert_eq!(
        decode(&bytes, &tight).map(dims),
        Err(kaimedia::Error::TooBig(Ceiling::Bytes))
    );
}
