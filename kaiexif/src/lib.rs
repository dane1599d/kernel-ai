//! kaiexif, an Exif metadata reader.
//!
//! - `find` locates the Exif block in a JPEG (APP1 `Exif\0\0`), a PNG (`eXIf`)
//!   or a WebP (`EXIF`) file; a bare TIFF block is taken as it is. It reads
//!   only chunk and segment headers, so the cost follows the headers, not the
//!   pixels.
//! - A bare TIFF block is taken whole, so a TIFF-based raw file (DNG, CR2, NEF)
//!   is read only up to `max_block`; raw files are not otherwise claimed.
//! - `parse_tiff` reads a block: the byte order (`II` or `MM`), IFD0, the Exif
//!   and GPS IFDs it points to, and IFD1's thumbnail place. `read` is both.
//!
//! What is read: orientation (with its `Transform`), `DateTimeOriginal`
//! and `DateTime`, the time zone offset, make and model, pixel dimensions,
//! exposure time, f-number, ISO and focal length, and the thumbnail's byte
//! range. GPS is read into `Exif::gps`, away from the rest; a caller that must
//! not show or share it passes `Limits { gps: false, .. }` (nothing of it is
//! read then) or calls `Exif::without_gps`.
//!
//! `show` formats the parsed values for an info panel (`1/250 s`, `f/2.8`,
//! `51°30′26″ N`), without parsing anything.
//!
//! What is refused and what is skipped:
//! - A block that is not TIFF, or whose IFD0 does not lie in it, is an
//!   `Error`; so is a ceiling (input, block, IFDs, entries per IFD, depth).
//! - A tag that cannot be used is skipped and counted in `Exif::skipped`: an
//!   unknown type, a count times size that overflows or lies past the block,
//!   text with control bytes or not UTF-8 or past `max_text`, a value out of
//!   range. A second copy of a tag is not read at all (the first wins, even if it failed).
//! - An IFD offset already visited is skipped, so a loop or two IFDs
//!   pointing at each other end at once (IFDs are read in the order they are
//!   found, so IFD0's Exif pointer wins over its next pointer); an IFD other
//!   than IFD0 that lies outside the block, or at an offset under 8, is skipped
//!   too, and its count is not held to the entries ceiling unless it fits. IFDs are read from a queue, not by
//!   recursion, so depth costs nothing on the stack.
//!
//! Work is bounded by the ceilings (at most `max_ifds` IFDs of `max_entries`
//! entries, each tag read once), whatever the file says.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod container;
mod fields;
pub mod show;
mod tiff;

pub use container::find;
pub use fields::{DateTime, Gps, Orientation, Rational, Transform};
pub use tiff::parse_tiff;

use alloc::string::String;
use core::fmt;
use core::ops::Range;

/// The ceilings one read runs under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The most bytes of file given to `find`.
    pub max_input: usize,
    /// The most bytes of Exif block.
    pub max_block: usize,
    /// The most IFDs read from one block.
    pub max_ifds: usize,
    /// The most entries one IFD may have.
    pub max_entries: usize,
    /// How deep IFD0's pointers may chain.
    pub max_depth: u8,
    /// The longest text value kept, in bytes.
    pub max_text: usize,
    /// Whether to read GPS at all.
    pub gps: bool,
}

impl Limits {
    /// 64 MiB of file, 16 MiB of block, 16 IFDs of 1,024 entries, depth 3,
    /// text to 1,024 bytes, GPS read.
    pub const DEFAULT: Limits = Limits {
        max_input: 64 << 20,
        max_block: 16 << 20,
        max_ifds: 16,
        max_entries: 1024,
        max_depth: 3,
        max_text: 1024,
        gps: true,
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
    Block,
    Ifds,
    Entries,
    Depth,
}

/// Why a read was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The bytes are none of JPEG, PNG, WebP or a TIFF block.
    Unknown,
    /// A segment or chunk is cut short or its length is past the file.
    Container,
    /// The block is not TIFF: the byte order or the magic number is wrong.
    Header,
    /// IFD0 does not lie in the block.
    Offset,
    /// The file claims more than a ceiling allows.
    TooBig(Ceiling),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Unknown => f.write_str("not a JPEG, PNG, WebP or TIFF block"),
            Error::Container => f.write_str("a segment or chunk is cut short"),
            Error::Header => f.write_str("not a TIFF header"),
            Error::Offset => f.write_str("IFD0 is outside the block"),
            Error::TooBig(c) => write!(f, "past the {c:?} ceiling"),
        }
    }
}

/// Exposure basics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Exposure {
    /// Seconds.
    pub time: Option<Rational>,
    pub f_number: Option<Rational>,
    pub iso: Option<u32>,
    /// Millimetres.
    pub focal_length: Option<Rational>,
}

/// What the block says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Exif {
    pub orientation: Option<Orientation>,
    pub date_time_original: Option<DateTime>,
    /// The `DateTime` tag: when the file was last changed.
    pub date_time: Option<DateTime>,
    /// The offset from UTC of `date_time_original`, in minutes
    /// (`OffsetTimeOriginal`, else `OffsetTime`).
    pub offset_minutes: Option<i16>,
    pub make: Option<String>,
    pub model: Option<String>,
    pub pixel_x: Option<u32>,
    pub pixel_y: Option<u32>,
    pub exposure: Exposure,
    /// The thumbnail's bytes, as a range of what was parsed (of the file, from
    /// `read`; of the block, from `parse_tiff`). It lies inside the block.
    pub thumbnail: Option<Range<usize>>,
    /// Kept apart from the rest; `None` when not read or not present.
    pub gps: Option<Gps>,
    /// Tags that were there but could not be used.
    pub skipped: u32,
}

impl Exif {
    /// This with its GPS removed.
    pub fn without_gps(mut self) -> Exif {
        self.gps = None;
        self
    }
}

/// Finds the Exif block in `file` and parses it: `None` if the file has none.
pub fn read(file: &[u8], limits: &Limits) -> Result<Option<Exif>, Error> {
    let Some(block) = find(file, limits)? else {
        return Ok(None);
    };
    let mut exif = parse_tiff(&file[block.clone()], limits)?;
    exif.thumbnail = exif
        .thumbnail
        .map(|t| t.start + block.start..t.end + block.start);
    Ok(Some(exif))
}
