//! kaithumb, picture thumbnails and fit-to-view scaling (P6 plan M-2's folder
//! browsing, M-1's "uipaint draws images as themselves"), sans-IO: decoded
//! RGBA8 in, RGBA8 out.
//!
//! [`thumbnail`] takes the pixels of a decoded image (kaibmp's or kaimedia's),
//! its Exif orientation (kaiexif's) and a kaiicc transform when it has an
//! embedded profile, and gives the picture upright, in sRGB, reduced to fit a
//! box with its aspect kept:
//!
//! 1. each of the eight orientations is applied by reading the source through
//!    the turn, so no turned copy of the whole picture is made;
//! 2. a profile's transform maps each pixel to sRGB;
//! 3. the colour is taken to linear light and premultiplied by its alpha, so
//!    averaging a half-transparent edge cannot darken it;
//! 4. a box filter reduces it by the whole factor the box allows, then one
//!    bilinear step takes it to the exact size, and the result is unpremultiplied
//!    and encoded back to sRGB (nearest of the 256 codes).
//!
//! A picture that already fits the box is not enlarged: it comes back turned
//! and converted, at its own size (copied as it is when there is nothing to
//! turn or convert). Each side is reduced by its own factor, so a thin
//! picture is averaged along its long side. Work is bounded by the input's pixels, and
//! memory by a few rows plus the output.
//!
//! [`wallpaper::wallpaper`] lays a picture on one or more screens (fill, fit,
//! stretch, centre, tile, or one picture spanning them) at each screen's own
//! physical size, by the same pipeline.
//!
//! Hostile input is refused by name, never a panic or an overflow: a side of 0
//! or past [`Limits::max_side`], pixels past [`Limits::max_pixels`], a buffer
//! that is not `width * height * 4` bytes, a box with a side of 0, and output
//! past [`Limits::max_output`].

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod scale;
mod tables;
pub mod wallpaper;

use alloc::vec::Vec;
use core::fmt;

pub use kaiexif::Orientation;
pub use kaiicc::Transform as ColorTransform;

/// Ceilings on what a call may be asked to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The longest side of the input, in pixels.
    pub max_side: u32,
    /// Pixels of input.
    pub max_pixels: u64,
    /// Pixels of output.
    pub max_output: u64,
    /// Screens one wallpaper call may fill.
    pub max_screens: usize,
    /// Pixels of output over all the screens of one wallpaper call.
    pub max_wallpaper: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_side: 16_384,
            max_pixels: 1 << 27,
            max_output: 1 << 24,
            max_screens: 8,
            // Two 8K screens, or eight 4K.
            max_wallpaper: 1 << 26,
        }
    }
}

/// Which ceiling was hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ceiling {
    Side,
    Pixels,
    Output,
}

/// Why a call was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// A side of the picture is 0.
    Dimensions,
    /// The buffer is not `width * height * 4` bytes.
    Buffer,
    /// A side of the box is 0.
    Box,
    /// A screen whose logical size is not positive, whose position or size is
    /// past 2^20 logical px, whose scale is 0 or past 10.0, or whose physical
    /// size is 0 on a side.
    Screen,
    /// No screens, or more than [`Limits::max_screens`].
    Screens,
    /// Two screens that overlap.
    Overlap,
    /// Past a ceiling in [`Limits`].
    TooBig(Ceiling),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Dimensions => f.write_str("a side of the picture is 0"),
            Error::Buffer => f.write_str("the buffer is not width * height * 4 bytes"),
            Error::Box => f.write_str("a side of the box is 0"),
            Error::Screen => {
                f.write_str("a screen's size, place, scale or physical size is not valid")
            }
            Error::Screens => f.write_str("no screens, or too many"),
            Error::Overlap => f.write_str("two screens overlap"),
            Error::TooBig(c) => write!(f, "past the {c:?} ceiling"),
        }
    }
}

/// A decoded picture: `width * height` RGBA8 pixels, top row first, straight
/// (not premultiplied) alpha.
#[derive(Clone, Copy, Debug)]
pub struct Source<'a> {
    pub width: u32,
    pub height: u32,
    pub rgba: &'a [u8],
}

/// A thumbnail, in the same layout as [`Source`], in sRGB.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thumb {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The size `width` by `height` takes to fit `box_w` by `box_h` with its
/// aspect kept, never larger than it is, and at least 1 on a side. Both are
/// nonzero.
pub fn fit(width: u32, height: u32, box_w: u32, box_h: u32) -> Result<(u32, u32), Error> {
    if width == 0 || height == 0 {
        return Err(Error::Dimensions);
    }
    if box_w == 0 || box_h == 0 {
        return Err(Error::Box);
    }
    if width <= box_w && height <= box_h {
        return Ok((width, height));
    }
    let (w, h, bw, bh) = (
        u64::from(width),
        u64::from(height),
        u64::from(box_w),
        u64::from(box_h),
    );
    // The side that is over by the larger share limits.
    let (tw, th) = if w * bh >= h * bw {
        (bw, ((h * bw + w / 2) / w).max(1))
    } else {
        (((w * bh + h / 2) / h).max(1), bh)
    };
    // Both are at most their sources' and the box's: they came from them.
    Ok((tw.min(w).min(bw) as u32, th.min(h).min(bh) as u32))
}

/// `source` upright by `orientation` (none is as stored), in sRGB by
/// `to_srgb` (none is taken to be sRGB already), reduced to fit `box_size`
/// (width, height).
pub fn thumbnail(
    source: &Source<'_>,
    orientation: Option<Orientation>,
    to_srgb: Option<&ColorTransform>,
    box_size: (u32, u32),
    limits: &Limits,
) -> Result<Thumb, Error> {
    let (turn, (ow, oh)) = prepare(source, orientation, limits)?;
    let (w, h) = (source.width, source.height);
    let (tw, th) = fit(ow, oh, box_size.0, box_size.1)?;
    if u64::from(tw) * u64::from(th) > limits.max_output {
        return Err(Error::TooBig(Ceiling::Output));
    }
    // Nothing to turn, convert or reduce: the pixels as they are, whatever
    // their alpha (premultiplied 16-bit light cannot hold every dark code at
    // an alpha of 1 to 12).
    if (tw, th) == (w, h) && to_srgb.is_none() && turn.rotate == 0 && !turn.flip {
        return Ok(Thumb {
            width: w,
            height: h,
            rgba: source.rgba.to_vec(),
        });
    }
    let mut rgba = Vec::with_capacity(tw as usize * th as usize * 4);
    let win = (scale::Axis::whole(ow), scale::Axis::whole(oh));
    scale::run(source, turn, to_srgb, (ow, oh), win, (tw, th), |_, row| {
        rgba.extend_from_slice(row);
    });
    Ok(Thumb {
        width: tw,
        height: th,
        rgba,
    })
}

/// Checks `source` against `limits` and gives its turn and its upright size.
pub(crate) fn prepare(
    source: &Source<'_>,
    orientation: Option<Orientation>,
    limits: &Limits,
) -> Result<(kaiexif::Transform, (u32, u32)), Error> {
    let (w, h) = (source.width, source.height);
    if w == 0 || h == 0 {
        return Err(Error::Dimensions);
    }
    if w.max(h) > limits.max_side {
        return Err(Error::TooBig(Ceiling::Side));
    }
    let pixels = u64::from(w) * u64::from(h);
    if pixels > limits.max_pixels {
        return Err(Error::TooBig(Ceiling::Pixels));
    }
    if pixels.checked_mul(4) != Some(source.rgba.len() as u64) {
        return Err(Error::Buffer);
    }
    let turn = orientation.map_or(
        kaiexif::Transform {
            flip: false,
            rotate: 0,
        },
        Orientation::transform,
    );
    let upright = match turn.swaps_axes() {
        true => (h, w),
        false => (w, h),
    };
    Ok((turn, upright))
}
