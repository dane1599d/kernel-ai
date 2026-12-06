//! kaivtt, WebVTT subtitles.
//!
//! `parse` reads a file as the spec's parser does, under ceilings:
//! - the header: `WEBVTT`, then nothing or a space or tab and a title; the
//!   lines after it up to an empty line are kept (unless one has `-->`, which
//!   starts the cues). A missing or wrong header, or bytes that are not UTF-8,
//!   is an error. A byte order mark is skipped, CR and CRLF are LF, NUL is
//!   U+FFFD.
//! - `REGION` and `STYLE` blocks before the first cue, kept as their text.
//! - cues: an optional id line, the timing line, settings, and the text as a
//!   tree of `Node`s. A block with no good timing (a bad stamp, minutes or
//!   seconds past 59, an end not after the start) is dropped and counted in
//!   `Track::skipped`, as are other blocks (notes). A line with `-->` ends the
//!   block before it, as the spec has it.
//! - settings: a setting not understood is ignored and the rest read; the
//!   defaults are the spec's.
//! - cue text: `c i b u ruby rt v lang`, timestamps, and the character
//!   references `&amp; &lt; &gt; &lrm; &rlm; &nbsp;` and `&#N;` `&#xH;`. A
//!   reference needs its `;` (the spec also takes a few without; here they
//!   stay text), and one that is not one stays text. Other tags, and end tags
//!   for what is not open, are dropped; what is open at the end is closed.
//!   `&#128;` to `&#159;` are the code points, not Windows-1252.
//!
//! Not read: `NOTE` blocks (dropped), line numbers with a fraction, cue text
//! language and CSS (the style text is kept for the caller), regions' fields.
//!
//! Ceilings (`Limits`): input, cues, bytes in a cue's text and id, a header or
//! region or style block, blocks, and nesting of elements (at most 256
//! whatever is asked). Past one is `Error::TooBig` or `TooDeep`. Work and
//! memory are linear in the input: lines are slices of one normalised copy,
//! and each cue's text is read in one pass.
//!
//! no_std with alloc; no dependencies.

#![no_std]

extern crate alloc;

mod parse;
mod settings;
mod text;
mod time;

pub use settings::{Align, Line, LineAlign, Percent, Position, PositionAlign, Settings, Vertical};
pub use text::{Kind, Node};

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Bytes of input.
    pub max_input: usize,
    /// Cues in the file.
    pub max_cues: usize,
    /// Bytes of one cue's text, and of its id.
    pub max_cue: usize,
    /// Bytes of the header lines, and of one region or style block.
    pub max_block: usize,
    /// Region and style blocks together.
    pub max_blocks: usize,
    /// Elements open at once in cue text.
    pub max_depth: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_input: 32 << 20,
            max_cues: 100_000,
            max_cue: 64 << 10,
            max_block: 64 << 10,
            max_blocks: 1024,
            max_depth: 32,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The first line is not `WEBVTT`, alone or before a space or tab.
    BadHeader,
    BadUtf8,
    /// Past a ceiling; the name says which.
    TooBig(&'static str),
    /// Cue text with elements nested past `max_depth`.
    TooDeep,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::BadHeader => f.write_str("not a WebVTT file: no WEBVTT header"),
            Error::BadUtf8 => f.write_str("not valid UTF-8"),
            Error::TooBig(what) => write!(f, "{what} is past its ceiling"),
            Error::TooDeep => f.write_str("cue text is nested too deeply"),
        }
    }
}

/// One cue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cue {
    pub id: Option<String>,
    /// Milliseconds.
    pub start: u64,
    /// Milliseconds, after `start`.
    pub end: u64,
    pub settings: Settings,
    pub text: Vec<Node>,
}

impl Cue {
    /// The text with the tags dropped.
    pub fn plain(&self) -> String {
        self.text.iter().map(Node::text).collect()
    }

    /// Whether the cue shows at `ms`: from its start up to, not at, its end.
    pub fn is_active(&self, ms: u64) -> bool {
        self.start <= ms && ms < self.end
    }
}

/// A parsed file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Track {
    /// What follows `WEBVTT` on the first line, trimmed.
    pub header: String,
    /// The header block's other lines.
    pub header_lines: Vec<String>,
    /// The text of each `REGION` block, after its first line.
    pub regions: Vec<String>,
    /// The text of each `STYLE` block, after its first line.
    pub styles: Vec<String>,
    /// In file order.
    pub cues: Vec<Cue>,
    /// Blocks dropped: no good timing, or not a cue.
    pub skipped: usize,
}

impl Track {
    pub fn parse(input: &[u8], limits: &Limits) -> Result<Track, Error> {
        parse::run(input, limits)
    }

    /// The cues showing at `ms`, in file order.
    pub fn active(&self, ms: u64) -> impl Iterator<Item = &Cue> + '_ {
        self.cues.iter().filter(move |c| c.is_active(ms))
    }
}

/// `Track::parse` with the default ceilings.
pub fn parse(input: &[u8]) -> Result<Track, Error> {
    Track::parse(input, &Limits::default())
}
