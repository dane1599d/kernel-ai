//! kaiplaylist, playlists and cue sheets for Music.
//!
//! Reading (each takes the bytes, the playlist's folder, the encoding to
//! assume and `Limits`; a UTF-8 byte order mark, and for M3U an `#EXTENC`,
//! override the encoding):
//! - `read_m3u`: M3U and extended M3U (`#EXTM3U`, `#EXTINF` duration and
//!   title, `#EXTENC`), UTF-8 or Latin-1. An `#EXTINF` that cannot be read is
//!   ignored; other `#` lines are comments. HLS (`#EXT-X-`) is
//!   `Error::Hls`: it is a stream manifest, not a playlist.
//! - `read_pls`: `[playlist]` with `FileN`, `TitleN`, `LengthN` and
//!   `NumberOfEntries`. The indices must be 1 to N with none missing or
//!   repeated, and `NumberOfEntries`, if there, must be N.
//! - `read_cue`: `FILE`, `TRACK`, `INDEX 00` and `INDEX 01` (`mm:ss:ff`, 75
//!   frames a second), `TITLE`, `PERFORMER` and `REM DATE`/`REM GENRE`; other
//!   commands are ignored, and every `TRACK` is taken as audio whatever data
//!   type it names. `CueSheet::spans` turns the tracks into sample
//!   ranges from each file's `Media`: a track starts at its `INDEX 01`,
//!   ends where the next one in that file starts (so a pregap is the previous
//!   track's tail; `pregap` says where it begins), and the last ends at the
//!   end of the file. Sample positions are `frames * rate / 75`, rounded
//!   down, in checked `u64`. `Media` is what `kaiaudio` gives: its `rate` and
//!   `frames()`.
//!
//! Writing: `write_m3u8` writes UTF-8 extended M3U.
//!
//! Playing: `Queue` is Music's play queue over track ids (`queue.rs`): play
//! next, add to the end, remove, move, clear, repeat off, all or one, a seeded
//! shuffle that plays every track once a round, and Back through a capped
//! history.
//!
//! What comes back: an `Entry` is a `Location` (a path inside the playlist's
//! folder, `/`-separated, or a remote `http`/`https` URL, which nothing here
//! fetches), a title and a duration. A path is refused, not repaired, when it
//! is empty, has a `..` segment, is absolute, starts with a drive letter, has
//! a backslash or a control character (NUL among them), has a scheme other
//! than `http` and `https` (`file:`, `javascript:`, ...) or an `http` URL
//! without a host or with `user@` before it, or is longer than `Limits::max_path`. An M3U or PLS keeps
//! going and lists the refused lines in `Playlist::refused`; a cue sheet's
//! `FILE` that is refused is an `Error`, since its tracks need it. A colon in a path's first segment makes
//! it a scheme (or a drive), so a file named `a:b.mp3` is refused unless it is
//! written `./a:b.mp3`. Percent
//! escapes are not decoded, so `%2e%2e` is a name, not `..`.
//!
//! Every ceiling is checked before anything is allocated for it: input,
//! lines, line length, entries (refused ones too) and the bytes of text kept.
//! No input makes a panic.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod cue;
mod m3u;
mod path;
mod pls;
mod queue;
mod text;

pub use cue::{CueFile, CueSheet, CueTrack, Media, TrackSpan, read_cue};
pub use m3u::{read_m3u, write_m3u8};
pub use path::{Location, Refusal};
pub use pls::read_pls;
pub use queue::{Back, MAX_HISTORY, MAX_TRACKS, Queue, QueueError, Removed, Repeat, TrackId};

use alloc::string::String;
use alloc::vec::Vec;

/// What text a file is in, when it does not say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    /// ISO 8859-1: each byte is the code point of that number.
    Latin1,
}

/// Ceilings on what a file may ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Bytes of file.
    pub max_input: usize,
    /// Lines in the file.
    pub max_lines: usize,
    /// Bytes in one line.
    pub max_line: usize,
    /// Entries, refused ones included (cue: files and tracks).
    pub max_entries: usize,
    /// Bytes of paths and titles kept, all together.
    pub max_output: usize,
    /// Bytes in one path or URL, resolved.
    pub max_path: usize,
    /// Bytes in one title; a longer one is dropped.
    pub max_text: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_input: 8 << 20,
            max_lines: 200_000,
            max_line: 8192,
            max_entries: 20_000,
            max_output: 16 << 20,
            max_path: 4096,
            max_text: 1024,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ceiling {
    Input,
    Lines,
    Line,
    Entries,
    Output,
}

/// One playlist entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub location: Location,
    pub title: Option<String>,
    /// Milliseconds; `None` when unknown (`-1`) or unreadable.
    pub duration_ms: Option<u64>,
}

/// A line whose path was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refused {
    /// 1-based.
    pub line: usize,
    pub why: Refusal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Playlist {
    pub entries: Vec<Entry>,
    pub refused: Vec<Refused>,
    /// The encoding the file was read in.
    pub encoding: Encoding,
}

/// Line numbers are 1-based.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    TooBig(Ceiling),
    /// A UTF-8 file with bytes that are not UTF-8.
    BadUtf8(usize),
    /// An `#EXTENC` that names an encoding this does not read.
    Encoding(usize),
    /// An HLS manifest (`#EXT-X-...`).
    Hls,
    /// A PLS that does not begin with `[playlist]`.
    NotPls,
    /// A line that is not what its place needs.
    Syntax(usize),
    /// A PLS index of 0, past `max_entries`, or not a number.
    Index(usize),
    /// A PLS key or cue index given twice.
    Duplicate(usize),
    /// A PLS index with no `File` (or a gap before it).
    Missing(u32),
    /// A PLS whose `NumberOfEntries` is not the number of files.
    Count {
        declared: u64,
        found: usize,
    },
    /// A `FILE` or the playlist's folder that is refused.
    Path(Refusal),
    /// A cue `TRACK` before any `FILE`.
    TrackBeforeFile(usize),
    /// A cue `INDEX` before any `TRACK`.
    IndexBeforeTrack(usize),
    /// A cue track number that is not 1 to 99.
    TrackNumber(usize),
    /// A cue track number not above the one before.
    TrackOrder(usize),
    /// Seconds of 60 or more.
    Time(usize),
    /// Frames of 75 or more.
    Frame(usize),
    /// A cue time before the one it must follow.
    Backwards(usize),
    /// `spans` on a sheet whose tracks start out of order or whose pregap is
    /// after the start (one `read_cue` never makes): the track's number.
    SpanBackwards(u8),
    /// A cue track with no `INDEX 01`.
    NoIndex(u8),
    /// `spans` given the wrong number of `Media`, or one with a rate of 0.
    Media,
    /// Sample arithmetic past `u64`.
    Overflow,
    /// A track that starts after its file ends.
    PastEnd(u8),
    /// A title with a control character, given to the writer.
    Title,
}

/// Tracks text kept against `Limits::max_output`.
pub(crate) struct Budget {
    used: usize,
    max: usize,
}

impl Budget {
    pub fn new(l: &Limits) -> Self {
        Budget {
            used: 0,
            max: l.max_output,
        }
    }
    pub fn take(&mut self, n: usize) -> Result<(), Error> {
        self.used = self.used.saturating_add(n);
        if self.used > self.max {
            return Err(Error::TooBig(Ceiling::Output));
        }
        Ok(())
    }
}
