//! kaivtt, WebVTT subtitles.
//!
//! White space is space, tab and form feed.
//!
//! `parse` reads a file as the spec's parser does, under ceilings:
//! - the header: `WEBVTT`, then nothing or a space or tab and a title; the
//!   lines after it up to an empty line are kept (unless one has `-->`, which
//!   starts the cues). A missing or wrong header, or bytes that are not UTF-8,
//!   is an error. A byte order mark is skipped, CR and CRLF are LF, NUL is
//!   U+FFFD.
//! - `REGION` and `STYLE` blocks before the first cue, kept as their text up
//!   to an empty line or a line with `-->`. `STYLE` or `REGION` followed by a
//!   timing line is a cue with that id.
//! - cues: an optional id line, the timing line, settings, and the text as a
//!   tree of `Node`s. Timing is read as the spec's parser reads it: white
//!   space around the arrow is skipped, not required, hours are any first part
//!   that is not two digits or is over 59 (up to nine digits), minutes and
//!   seconds are two digits and at most 59. An end at or before the start is
//!   kept, as in the spec; such a cue is never active. A block with no good
//!   timing, and other blocks (notes), are dropped and counted in
//!   `Track::skipped`, up to the next empty line or line with `-->`, which
//!   ends a block as the spec has it.
//! - settings: a setting not understood is ignored and the rest read; the
//!   defaults are the spec's; `line:` and `position:` without an alignment
//!   keep an earlier one.
//! - cue text: `c i b u ruby rt v lang`, timestamps, and the character
//!   references `&amp; &lt; &gt; &lrm; &rlm; &nbsp; &quot; &apos;` and `&#N;`
//!   `&#xH;`, also in annotations. Not the rest of HTML's names, and a
//!   reference needs its `;` (the spec also takes a few without); one that is
//!   not a reference stays text. `&#128;` to `&#159;` are the code points, not
//!   Windows-1252. Other tags, and end tags for what is not open (an end tag's
//!   name is all the text in it: `</i >` is not `</i>`), are dropped; what is
//!   open at the end is closed.
//!
//! Not read: `NOTE` blocks (dropped), line numbers with a fraction, cue text
//! language and CSS (the style text is kept for the caller), regions' fields.
//!
//! Ceilings (`Limits`): input, cues, nodes in all the cues (an element, a text
//! run, a timestamp and each class is one), header, region and
//! style bytes, blocks. A cue past its own ceiling (text or id bytes, timing
//! line bytes, element nesting, at most 256 whatever is asked) is dropped and
//! counted in `skipped`, so one bad cue does not cost the rest; the others are
//! `Error::TooBig`. Work is linear in the input, and memory too: lines are
//! read by position, cue text in one pass, and at most `max_nodes` nodes are
//! kept, each about 100 to 400 bytes.
//!
//! `parse_srt` and `Track::parse_srt` read SubRip (`.srt`) into the same
//! `Track` (see `srt.rs`).
//!
//! no_std with alloc; no dependencies.

#![no_std]

extern crate alloc;

mod parse;
mod settings;
mod srt;
mod text;
mod time;

pub use settings::{Align, Line, LineAlign, Percent, Position, PositionAlign, Settings, Vertical};
pub use srt::parse_srt;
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
    /// Nodes (text, element and timestamp) in all the cues together.
    pub max_nodes: usize,
    /// Bytes of a timing line with its settings.
    pub max_timing: usize,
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
            max_nodes: 250_000,
            max_timing: 4096,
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
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::BadHeader => f.write_str("not a WebVTT file: no WEBVTT header"),
            Error::BadUtf8 => f.write_str("not valid UTF-8"),
            Error::TooBig(what) => write!(f, "{what} is past its ceiling"),
        }
    }
}

/// One cue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cue {
    pub id: Option<String>,
    /// Milliseconds.
    pub start: u64,
    /// Milliseconds; not after `start` makes a cue that is never active.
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
