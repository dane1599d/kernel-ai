//! kaibmp, BMP and ICO/CUR decoding to RGBA8.
//!
//! - `decode_bmp`: a `.bmp` file. Headers CORE (12 bytes), INFO (40, 52, 56) and V4/V5
//!   (108, 124); 1, 4 and 8 bits through a palette, 16, 24 and 32 bits direct;
//!   `BI_RGB`, `BI_BITFIELDS` (16 and 32 bits), `BI_RLE8` and `BI_RLE4`; rows bottom-up or,
//!   with a negative height, top-down. Alpha is read only from a bit mask the
//!   file gives (V4/V5 or INFO bitfields); else the pixel is opaque. Pixels an RLE
//!   file never writes are transparent black. JPEG and PNG compression, and
//!   `ALPHABITFIELDS`, are `Unsupported`.
//! - `Icon`: a `.ico` or `.cur` directory. `best` picks the entry closest to a
//!   size (the larger on a tie, then more colour); `decode` returns an entry's
//!   pixels, or for a PNG entry its bytes, for the image decoder. A DIB entry
//!   has twice its height (colour, then a 1-bit AND mask): a 32-bit entry with
//!   any alpha keeps it, any other takes opacity from the mask.
//!
//! Every ceiling is checked before anything is allocated, and a file's
//! claims are checked against the file before the output is: a header that
//! claims more than the file holds is refused without the allocation. A bad file
//! is an `Error`, never a panic.
//!
//! Callers should pass `Limits` as tight as their use: an RLE file of two bytes
//! is a blank image the size its header says, so the ceilings alone decide what
//! it costs (up to 128 MB at the defaults). A favicon wants a `max_side` of 256
//! or less. Where browsers are lenient this is too: an RLE run past its row is
//! clipped, a palette index past the table is black, a BMP's colour count is
//! clamped or ignored, a zero alpha channel in a BMP is no alpha, and a 32-bit
//! icon with alpha needs no mask. An icon's palette count is strict.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod dib;
mod ico;
mod pixels;
mod rle;

pub use ico::{Entry, Frame, Icon};

use alloc::vec::Vec;
use core::fmt;

/// The most pixels any decode may produce, whatever `Limits` say: 64 MP.
pub const MAX_PIXELS: u64 = 64_000_000;

/// The ceilings one decode runs under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The most bytes of file read.
    pub max_input: usize,
    /// The widest and tallest an image may be.
    pub max_side: u32,
    /// The most pixels in one image (never past `MAX_PIXELS`).
    pub max_pixels: u64,
    /// The most entries an icon directory may have.
    pub max_entries: usize,
}

impl Limits {
    /// 64 MiB of file, 16,384 pixels a side, 32 megapixels, 256 entries.
    pub const DEFAULT: Limits = Limits {
        max_input: 64 << 20,
        max_side: 16_384,
        max_pixels: 32_000_000,
        max_entries: 256,
    };
}

impl Default for Limits {
    fn default() -> Self {
        Limits::DEFAULT
    }
}

/// Which ceiling a file went past.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ceiling {
    Input,
    Side,
    Pixels,
    Entries,
}

/// Why a decode was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Not a BMP: the first bytes are not `BM`.
    NotBmp,
    /// Not an icon or cursor: the directory header is wrong.
    NotIcon,
    /// The file ends before what it says is there.
    Truncated,
    /// A pixel data offset is before the headers or past the file.
    Offset,
    /// An icon entry points into the directory or past the file, or is empty.
    Directory,
    /// The header is a size or shape that is none of the known ones.
    Header,
    /// A width or height of zero, a negative width, or an odd icon height.
    Dimensions,
    /// A format the decoder does not read.
    Unsupported(&'static str),
    /// Bit masks that are empty, overlapping, split or wider than a pixel.
    Bitfields,
    /// A palette larger than its bit depth allows, or an index past it.
    Palette,
    /// An RLE run, delta or literal that leaves its row or the image.
    Rle,
    /// An icon with no entries.
    Empty,
    /// An entry index past the directory.
    NoEntry,
    /// A row's size does not fit the machine's.
    Stride,
    /// The output could not be allocated.
    Memory,
    /// The file claims more than a ceiling allows.
    TooBig(Ceiling),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotBmp => f.write_str("not a BMP file"),
            Error::NotIcon => f.write_str("not an icon or cursor file"),
            Error::Truncated => f.write_str("the file is cut short"),
            Error::Offset => f.write_str("a data offset is out of place"),
            Error::Directory => f.write_str("an icon entry is outside the file"),
            Error::Header => f.write_str("an unknown header"),
            Error::Dimensions => f.write_str("the size is zero or negative"),
            Error::Unsupported(what) => write!(f, "unsupported {what}"),
            Error::Bitfields => f.write_str("the colour masks are not usable"),
            Error::Palette => f.write_str("the palette is too large or an index is past it"),
            Error::Rle => f.write_str("an RLE code leaves the image"),
            Error::Empty => f.write_str("the icon has no entries"),
            Error::NoEntry => f.write_str("no such icon entry"),
            Error::Stride => f.write_str("a row is too long for this machine"),
            Error::Memory => f.write_str("out of memory"),
            Error::TooBig(c) => write!(f, "past the {c:?} ceiling"),
        }
    }
}

/// A decoded image: `width * height` RGBA8 pixels, top row first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Decodes a `.bmp` file.
pub fn decode_bmp(data: &[u8], limits: &Limits) -> Result<Image, Error> {
    if data.len() > limits.max_input {
        return Err(Error::TooBig(Ceiling::Input));
    }
    if data.len() < 2 || &data[..2] != b"BM" {
        return Err(Error::NotBmp);
    }
    let offset = dib::le32(data, 10)? as usize;
    if offset < 14 || offset > data.len() {
        return Err(Error::Offset);
    }
    dib::decode(&data[14..], Some(offset - 14), false, limits)
}

/// Decodes the icon entry closest to `want` pixels: a convenience for
/// `Icon::parse`, `best` and `decode`.
pub fn decode_icon<'a>(data: &'a [u8], want: u32, limits: &Limits) -> Result<Frame<'a>, Error> {
    let icon = Icon::parse(data, limits)?;
    let at = icon.best(want).ok_or(Error::Empty)?;
    icon.decode(at)
}
