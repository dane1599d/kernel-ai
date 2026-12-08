//! kaisniff, MIME types and content sniffing, after the WHATWG MIME Sniffing
//! standard. The tables are written out as code from the standard's data.
//!
//! - `Mime::parse` and `Mime::serialize`: type, subtype and parameters. A
//!   parameter that cannot be kept (a bad name or value, a repeat of an
//!   earlier name) is dropped and counted in `Mime::dropped`, as the standard
//!   has it; a value in quotes may hold `\"` and `\\`. What fails is the
//!   essence: `Empty`, `TooLong`, `NoSlash`, `BadType`, `BadSubtype`. Our
//!   ceilings never fail what the standard would parse: a value past
//!   `max_mime` is read as far as that (`Mime::truncated`) and parameters past
//!   `max_params` are counted in `dropped`; only an essence that does not fit,
//!   or whose subtype runs past the cut (white space then a byte other than
//!   `;`), is `TooLong`.
//! - `sniff` is the standard's algorithm, given the start of the resource and
//!   its `Content-Type` (if any: the last header's value as it came; a comma
//!   list is not split). A value too long to read as a type is not sniffed up
//!   to anything scriptable. An unknown type (none, `unknown/unknown`,
//!   `application/unknown`, `*/*`, or one that does not parse) is identified
//!   from the bytes: HTML and XML signatures, PDF, PostScript, byte order
//!   marks (text), images, audio and video, archives, then text or binary.
//!   The standard's other rules: a supplied image type may become another
//!   image type, and audio, video and `application/ogg` another of those,
//!   and nothing else is touched; an XML or HTML type stays as it is;
//!   `text/plain` is only ever checked for text or binary when the server is
//!   the kind that sends it by mistake (the standard's four Apache headers),
//!   so it never becomes HTML or script. `nosniff` (`parse_nosniff`) returns
//!   the supplied type as it is, and for an unknown type it skips the
//!   patterns that could run script (HTML, XML, PDF and PostScript; skipping
//!   PostScript is a deliberate deviation).
//! - Beyond the standard: `audio/flac` (`fLaC`), fonts (TrueType, OpenType,
//!   collections, WOFF, WOFF2, EOT; `sniff_font` alone, and in the unknown
//!   path only when the header also has a byte that text lacks, since `wOFF`
//!   and `OTTO` are text), a byte order mark only in a header of four bytes or more, a lone MPEG audio//!   frame as MP3, and, when the
//!   result is `application/zip`, `refine_zip`: an ODF `mimetype` entry names
//!   the document type, and a `[Content_Types].xml` entry followed by a
//!   `word/`, `xl/` or `ppt/` entry names the OOXML one. `refine_zip` reads
//!   local file headers only, so it needs the entries' sizes to be in them
//!   (a zip written with data descriptors is left as `application/zip`),
//!   and it looks at up to `Limits::max_zip` bytes. The patterns of the
//!   standard look at the first `Limits::max_header` (1445), as it says.
//! - `check_extension` reports a file name whose extension names a different
//!   type than the content (`ExtCheck::Disagrees`); `reader_for` says which of
//!   the merged readers takes a type (`Reader`).
//!
//! Polyglots go the standard's way: the patterns are tried in its order and
//! the first that matches wins, so a GIF with HTML after it is a GIF, a
//! file that starts `%PDF-` is a PDF whatever follows, and HTML that carries
//! `GIF89a` later is HTML. An image is never sniffed to anything but an
//! image, and `text/plain` never to a scriptable type.
//!
//! Nothing allocates for the bytes: the only allocations are the parsed
//! `Mime`, bounded by `max_mime` and `max_params`. No input makes a panic.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod ext;
mod mime;
mod patterns;
mod sniff;
mod zipsniff;

pub use ext::{ExtCheck, Reader, check_extension, reader_for};
pub use mime::{Mime, Param};
pub use sniff::{Verdict, parse_nosniff, sniff, sniff_font};
pub use zipsniff::refine_zip;

/// Ceilings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Bytes of a `Content-Type` value.
    pub max_mime: usize,
    /// Parameters kept on a type.
    pub max_params: usize,
    /// Bytes of content the standard's patterns look at.
    pub max_header: usize,
    /// Bytes `refine_zip` looks at.
    pub max_zip: usize,
    /// Zip entries `refine_zip` steps over.
    pub max_zip_entries: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_mime: 4096,
            max_params: 64,
            max_header: 1445,
            max_zip: 64 << 10,
            max_zip_entries: 64,
        }
    }
}

/// Why a MIME type did not parse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Nothing but white space.
    Empty,
    /// A type and subtype that do not fit in `Limits::max_mime` bytes, or a
    /// subtype that runs past them: white space and then a byte other than `;`
    /// follow the cut (the rest of a longer value is read as far as it goes:
    /// `Mime::truncated`).
    TooLong,
    /// No `/`.
    NoSlash,
    /// A type that is empty or has a byte that is not an HTTP token byte.
    BadType,
    /// A subtype that is empty or has such a byte.
    BadSubtype,
}
