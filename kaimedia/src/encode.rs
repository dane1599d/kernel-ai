//! PNG encoding (plan §6.2 D-3: a screenshot is "saved to
//! /home/user/Pictures/Screenshots and put on the clipboard"; M-2: a rotated
//! picture is saved): RGBA8 or RGB8 pixels to a PNG, through the `png` crate
//! the decoder already uses.
//!
//! - **Deterministic.** The same pixels give the same bytes: a fixed compression
//!   ([`Compression::Fast`]) and a fixed filter ([`Filter::Adaptive`], which
//!   chooses by a rule on the rows, not by the clock), no threads.
//! - **Nothing but the picture.** The chunks are `IHDR`, `sRGB` (perceptual),
//!   `IDAT` and `IEND`: no text, no time, no Exif, no physical size.
//! - **No alpha that does nothing.** An RGBA8 image whose every pixel is opaque
//!   is written as RGB8, a third smaller, and decodes to the same RGBA8.
//! - **Checked.** The buffer must be exactly `width * height * channels` bytes,
//!   worked out with checked arithmetic; a side of 0, a side or a pixel count
//!   past [`EncodeLimits`], or output past [`EncodeLimits::max_output`] (stopped
//!   as the bytes are written, not after) is an [`EncodeError`] naming it.
//!   Nothing here panics on any input.
//!
//! **Memory.** The one copy this makes is the RGB form of an opaque RGBA image
//! (3/4 of its size); `png` filters and compresses a row at a time, and the
//! output grows in a vector. Peak heap for a 3840x2160 RGBA8 screenshot
//! (33,177,600 bytes, flat panels and text-like stripes), by `tests/encode.rs`:
//! 25,007 KiB when it is opaque (the RGB copy, 24 MiB, and about 0.6 MiB), 830
//! KiB when it is not; the PNGs are 161 and 201 KiB.

use crate::{Ceiling, Limits};
use png::{BitDepth, ColorType, Compression, Encoder, Filter, SrgbRenderingIntent};
use std::fmt;
use std::io::{self, Write};

/// What the pixels are: bytes in this order, row by row, no padding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Rgb8,
    Rgba8,
}

impl Layout {
    pub fn channels(self) -> usize {
        match self {
            Layout::Rgb8 => 3,
            Layout::Rgba8 => 4,
        }
    }
}

/// The ceilings one encode runs under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EncodeLimits {
    /// The widest and tallest an image may be, in pixels.
    pub max_side: u32,
    /// The most pixels in an image.
    pub max_pixels: u64,
    /// The most bytes of PNG written.
    pub max_output: usize,
}

impl EncodeLimits {
    /// What [`Limits::DEFAULT`] decodes: the same sides and pixels, and as many
    /// bytes of file as it reads, so anything written can be read back.
    pub const DEFAULT: EncodeLimits = EncodeLimits {
        max_side: Limits::DEFAULT.max_side,
        max_pixels: Limits::DEFAULT.max_pixels,
        max_output: Limits::DEFAULT.max_input,
    };
}

impl Default for EncodeLimits {
    fn default() -> Self {
        EncodeLimits::DEFAULT
    }
}

/// Why an encode was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EncodeError {
    /// A width or a height of 0.
    Empty,
    /// A side ([`Ceiling::Side`]) or the pixel count ([`Ceiling::Pixels`]) past
    /// the limits.
    TooBig(Ceiling),
    /// The buffer is not `width * height * channels` bytes: what it should be
    /// (`None` when that number does not fit), and what it is.
    Length { expected: Option<u64>, got: usize },
    /// The PNG would be longer than [`EncodeLimits::max_output`].
    Output(usize),
    /// The `png` crate's own words, for a failure none of these names.
    Encoder(String),
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EncodeError::Empty => f.write_str("the image has no pixels"),
            EncodeError::TooBig(c) => write!(f, "the image is too big ({c:?})"),
            EncodeError::Length {
                expected: Some(e),
                got,
            } => write!(f, "the pixels are {got} bytes, not the {e} the size needs"),
            EncodeError::Length {
                expected: None,
                got,
            } => write!(
                f,
                "the pixels are {got} bytes, and the size needs more than can be counted"
            ),
            EncodeError::Output(max) => write!(f, "the PNG is longer than {max} bytes"),
            EncodeError::Encoder(why) => write!(f, "the PNG could not be written: {why}"),
        }
    }
}

impl std::error::Error for EncodeError {}

/// A writer that fails once `max` bytes would be passed, and says so.
struct Capped {
    out: Vec<u8>,
    max: usize,
    over: bool,
}

impl Write for Capped {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.out.len().saturating_add(buf.len()) > self.max {
            self.over = true;
            return Err(io::Error::other("the PNG is too long"));
        }
        self.out.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// `pixels` as a PNG, under `limits`: 8 bits a channel, sRGB, RGB when no pixel
/// of an RGBA image is transparent.
pub fn encode_png(
    width: u32,
    height: u32,
    layout: Layout,
    pixels: &[u8],
    limits: &EncodeLimits,
) -> Result<Vec<u8>, EncodeError> {
    if width == 0 || height == 0 {
        return Err(EncodeError::Empty);
    }
    if width > limits.max_side || height > limits.max_side {
        return Err(EncodeError::TooBig(Ceiling::Side));
    }
    let count = u64::from(width) * u64::from(height);
    if count > limits.max_pixels {
        return Err(EncodeError::TooBig(Ceiling::Pixels));
    }
    // Checked, though the ceilings keep it small on a 64-bit machine: a caller
    // may set them higher, and a 32-bit usize is smaller.
    let expected = count.checked_mul(layout.channels() as u64);
    let fits = expected.and_then(|e| usize::try_from(e).ok());
    if fits != Some(pixels.len()) {
        return Err(EncodeError::Length {
            expected,
            got: pixels.len(),
        });
    }
    let opaque = layout == Layout::Rgba8 && pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
    let rgb: Vec<u8>;
    let (color, data) = match (layout, opaque) {
        (Layout::Rgb8, _) => (ColorType::Rgb, pixels),
        (Layout::Rgba8, false) => (ColorType::Rgba, pixels),
        (Layout::Rgba8, true) => {
            rgb = pixels
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2]])
                .collect();
            (ColorType::Rgb, rgb.as_slice())
        }
    };
    let mut sink = Capped {
        out: Vec::new(),
        max: limits.max_output,
        over: false,
    };
    let result = write(&mut sink, width, height, color, data);
    if sink.over {
        return Err(EncodeError::Output(limits.max_output));
    }
    result.map_err(|e| EncodeError::Encoder(e.to_string()))?;
    Ok(sink.out)
}

fn write(
    sink: &mut Capped,
    width: u32,
    height: u32,
    color: ColorType,
    data: &[u8],
) -> Result<(), png::EncodingError> {
    let mut encoder = Encoder::new(&mut *sink, width, height);
    encoder.set_color(color);
    encoder.set_depth(BitDepth::Eight);
    encoder.set_compression(Compression::Fast);
    encoder.set_filter(Filter::Adaptive);
    encoder.set_source_srgb(SrgbRenderingIntent::Perceptual);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(data)?;
    writer.finish()
}
