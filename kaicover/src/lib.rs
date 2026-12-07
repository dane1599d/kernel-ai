//! kaicover, embedded cover art and thumbnails (P6 plan M-5's library view and
//! M-2's folder browsing), sans-IO: bytes in, a list of pictures out.
//!
//! - [`read_flac`]: the PICTURE blocks of a FLAC file (and any
//!   `METADATA_BLOCK_PICTURE` in its Vorbis comment block). The picture is a
//!   range of the file, so nothing is copied.
//! - [`read_ogg`]: the `METADATA_BLOCK_PICTURE` comments of an Ogg Vorbis or
//!   Opus file. The comment packet is found with an Ogg page reader of this
//!   crate's own that checks the capture pattern, the page sequence and every
//!   page's CRC, and the picture is decoded from base64 (strict: RFC 4648's
//!   alphabet, padding required, no white space, no stray bits).
//! - [`read_exif`]: the thumbnail an Exif block carries, through kaiexif's
//!   thumbnail range, which is checked to lie inside the file.
//! - [`read`] picks one of them by sniffing the file with kaisniff.
//!
//! What a picture is: its type (front cover and so on), the MIME type it
//! claims, the type its bytes sniff as, whether the two agree, a description
//! with the control, bidirectional and invisible characters taken out (as
//! kaimail's `safe_filename` does), the claimed size and depth, and its bytes.
//! The bytes are not decoded here: that is the caller's, with kaimedia or
//! kaibmp, and the claimed size is only a claim.
//!
//! Rules kept: a picture must sniff as PNG, JPEG, GIF, WebP or BMP, or it is
//! refused (an HTML or SVG file that claims `image/png` is refused, an image
//! that claims another type is kept and reported as disagreeing); the link
//! form (`-->`, a URL in place of a picture) is refused and nothing is ever
//! fetched; the number of pictures, a picture's size, the base64's length, the
//! comment packet, the pages walked and the text kept are all under
//! [`Limits`], checked before anything is allocated for them. A bad picture
//! is a [`Refused`] entry and the others are still read; a file whose own
//! structure is bad (a block or page past the end, a bad CRC, a missing page)
//! is an [`Error`].
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod b64;
mod block;
mod exif;
mod flac;
mod ogg;
mod text;

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use core::ops::Range;

pub use b64::decode_base64;
pub use exif::read_exif;
pub use flac::read_flac;
pub use ogg::read_ogg;
pub use text::clean_text;

/// Ceilings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Bytes of file given to a reader.
    pub max_input: usize,
    /// Pictures looked at; further ones are counted in `Covers::dropped`.
    pub max_pictures: usize,
    /// One picture's bytes.
    pub max_picture: usize,
    /// One comment's base64, in bytes.
    pub max_base64: usize,
    /// One metadata block, or an Ogg comment packet, in bytes.
    pub max_block: usize,
    /// Metadata blocks walked in a FLAC file.
    pub max_blocks: usize,
    /// Ogg pages walked before the comment packet is complete.
    pub max_pages: usize,
    /// Comments walked in one comment packet.
    pub max_comments: usize,
    /// A description or MIME string, in bytes kept.
    pub max_text: usize,
    /// Handed to kaisniff.
    pub sniff: kaisniff::Limits,
    /// Handed to kaiexif (its `max_input` is `max_input` here by default, not
    /// kaiexif's own 64 MiB: a photo is read whole).
    pub exif: kaiexif::Limits,
}

impl Default for Limits {
    /// 1 GiB of file, 32 pictures of 16 MiB, 22 MiB of base64 (what 16 MiB
    /// comes to), 32 MiB of block, 4,096 blocks, 1,024 pages, 4,096 comments,
    /// 1,024 bytes of text.
    fn default() -> Self {
        Limits {
            max_input: 1 << 30,
            max_pictures: 32,
            max_picture: 16 << 20,
            max_base64: 22 << 20,
            max_block: 32 << 20,
            max_blocks: 4096,
            max_pages: 1024,
            max_comments: 4096,
            max_text: 1024,
            sniff: kaisniff::Limits::default(),
            exif: kaiexif::Limits {
                max_input: 1 << 30,
                ..kaiexif::Limits::DEFAULT
            },
        }
    }
}

/// What a picture is of: the ID3v2 `APIC` types, which FLAC and Vorbis use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Other,
    FileIcon32,
    OtherFileIcon,
    FrontCover,
    BackCover,
    Leaflet,
    Media,
    LeadArtist,
    Artist,
    Conductor,
    Band,
    Composer,
    Lyricist,
    RecordingLocation,
    DuringRecording,
    DuringPerformance,
    ScreenCapture,
    BrightFish,
    Illustration,
    BandLogo,
    PublisherLogo,
    /// A number past the table.
    Unknown(u32),
    /// An Exif thumbnail.
    Thumbnail,
}

impl Kind {
    pub(crate) fn from_number(n: u32) -> Kind {
        use Kind::*;
        const T: [Kind; 21] = [
            Other,
            FileIcon32,
            OtherFileIcon,
            FrontCover,
            BackCover,
            Leaflet,
            Media,
            LeadArtist,
            Artist,
            Conductor,
            Band,
            Composer,
            Lyricist,
            RecordingLocation,
            DuringRecording,
            DuringPerformance,
            ScreenCapture,
            BrightFish,
            Illustration,
            BandLogo,
            PublisherLogo,
        ];
        T.get(n as usize).copied().unwrap_or(Unknown(n))
    }
}

/// Where a picture came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Flac,
    OggVorbis,
    OggOpus,
    Exif,
}

/// Whether the type a picture claims is the type its bytes sniff as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Claim {
    Agrees,
    /// Another type: the bytes are what to go by.
    Disagrees,
    /// Nothing claimed (an empty string, or an Exif thumbnail).
    Unclaimed,
}

/// A picture's bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Data {
    /// A range of the file that was read (checked to lie inside it).
    Range(Range<usize>),
    /// Decoded (from base64).
    Bytes(Vec<u8>),
}

/// One picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub source: Source,
    pub kind: Kind,
    /// The MIME type as claimed (printable ASCII, at most `max_text` bytes).
    pub claimed: String,
    /// What the bytes sniff as: `image/png`, `image/jpeg`, `image/gif`,
    /// `image/webp` or `image/bmp`.
    pub mime: &'static str,
    pub claim: Claim,
    /// Cleaned: see [`clean_text`].
    pub description: String,
    /// The size, depth and colour count the block claims (0 when it has no
    /// such claim); not checked against the picture.
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub colors: u32,
    pub data: Data,
}

impl Picture {
    /// The picture's bytes; `file` is what was read. `None` if a range does not
    /// lie in `file` (it was another file).
    pub fn bytes<'a>(&'a self, file: &'a [u8]) -> Option<&'a [u8]> {
        match &self.data {
            Data::Range(r) => file.get(r.clone()),
            Data::Bytes(b) => Some(b),
        }
    }

    /// The picture's length in bytes.
    pub fn len(&self) -> usize {
        match &self.data {
            Data::Range(r) => r.end - r.start,
            Data::Bytes(b) => b.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Why a candidate was not kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The MIME type is `-->`: a URL stands in for the picture. Never fetched.
    Link,
    /// A length runs past its block, or a field is cut short.
    Length,
    /// The MIME type is not printable ASCII, or is past `max_text`.
    Mime,
    /// The picture, its base64 or its block is past a ceiling.
    TooBig,
    /// The base64 is not canonical.
    Base64,
    /// The bytes are not PNG, JPEG, GIF, WebP or BMP.
    NotAnImage,
}

/// A candidate that was not kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refused {
    /// Which candidate, counting from 0 in the order they were met.
    pub index: usize,
    pub why: Refusal,
}

/// What a reader found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Covers {
    pub pictures: Vec<Picture>,
    pub refused: Vec<Refused>,
    /// Candidates past `max_pictures`, not looked at.
    pub dropped: u32,
    /// Comments not read: those past `max_comments` (as many as the packet's
    /// count claims), and a comment block over `max_block` (one each). Pictures
    /// may be among them.
    pub skipped: u32,
}

impl Covers {
    /// The picture to show: the first front cover, else the first that is not
    /// a thumbnail, else the first.
    pub fn best(&self) -> Option<&Picture> {
        let first = |f: &dyn Fn(&Picture) -> bool| self.pictures.iter().find(|p| f(p));
        first(&|p| p.kind == Kind::FrontCover)
            .or_else(|| first(&|p| p.kind != Kind::Thumbnail))
            .or_else(|| self.pictures.first())
    }
}

/// Which ceiling a file went past.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ceiling {
    Input,
    Block,
    Blocks,
    Pages,
}

/// Why a file was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Not a FLAC, Ogg Vorbis, Opus, JPEG, PNG or WebP file (or an Ogg of
    /// another codec).
    Unsupported,
    /// A block, page or comment runs past the end of what there is.
    Truncated,
    /// A FLAC block that cannot be (type 127), or a comment packet that is
    /// not one.
    Malformed,
    /// An Ogg page with a bad capture pattern or version.
    Page,
    /// An Ogg page whose CRC is not its bytes'.
    Crc,
    /// An Ogg page missing, repeated, out of order or continuing nothing.
    Sequence,
    TooBig(Ceiling),
    Exif(kaiexif::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Unsupported => f.write_str("not a file with pictures this reads"),
            Error::Truncated => f.write_str("a block or page runs past the end"),
            Error::Malformed => f.write_str("a malformed block or comment packet"),
            Error::Page => f.write_str("not an Ogg page"),
            Error::Crc => f.write_str("an Ogg page's CRC is wrong"),
            Error::Sequence => f.write_str("an Ogg page is missing or out of order"),
            Error::TooBig(c) => write!(f, "past the {c:?} ceiling"),
            Error::Exif(e) => write!(f, "exif: {e}"),
        }
    }
}

/// The pictures in `file`, whichever kind it is: sniffed by kaisniff as FLAC,
/// Ogg (Vorbis or Opus) or an image that may carry Exif (JPEG, PNG, WebP).
pub fn read(file: &[u8], limits: &Limits) -> Result<Covers, Error> {
    if file.len() > limits.max_input {
        return Err(Error::TooBig(Ceiling::Input));
    }
    match kaisniff::sniff(file, None, true, &limits.sniff)
        .essence()
        .as_str()
    {
        "audio/flac" => read_flac(file, limits),
        "application/ogg" | "audio/ogg" => read_ogg(file, limits),
        "image/jpeg" | "image/png" | "image/webp" => read_exif(file, limits),
        _ => Err(Error::Unsupported),
    }
}
