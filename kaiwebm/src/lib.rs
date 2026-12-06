//! A WebM/Matroska demuxer with no codec (P6 groundwork: plan 6.3 M-6 and
//! 4.1 B-17's container half). It reads a whole file already in memory and
//! yields its frames, each with its track, its timestamp, its keyframe flag
//! and a slice of the input. It decodes no video and no audio.
//!
//! - EBML ids and sizes, Segment, Info, Tracks (codec id, video and audio
//!   parameters, CodecPrivate), Cluster, SimpleBlock and BlockGroup with
//!   Xiph, EBML and fixed-size lacing, and Cues.
//! - [`Demuxer::next_frame`] walks the clusters in order; [`Demuxer::seek`]
//!   goes to the cluster a Cue names.
//!
//! Nothing is allocated from a size the file declares before it has been
//! checked against the bytes that are there, the work is linear in the input
//! (at most about three times its length; [`Demuxer::work`] counts it),
//! nesting is by structure and never by
//! recursion, and a hostile file is an [`Error`], never a panic. An unknown
//! size is accepted for a Segment and a Cluster only.
//!
//! Not here: decoding, I/O, and the file formats other than WebM and
//! Matroska (an EBML DocType of `webm` or `matroska`).

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod demux;
mod ebml;
mod lace;
mod meta;

pub use demux::{CuePoint, Demuxer, Frame};
pub use meta::{Audio, Info, Track, TrackKind, Video};

/// What went wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The input ends inside an element header.
    Truncated,
    /// An element id that is not one to four bytes.
    BadId,
    /// A size that is not one to eight bytes.
    BadSize,
    /// An element whose size runs past its parent, or past the buffer.
    PastEnd,
    /// An unknown size on an element that may not have one.
    UnknownSize,
    /// No EBML header, or a DocType that is not `webm` or `matroska`.
    BadHeader,
    /// No Segment.
    NoSegment,
    /// A Segment with no Tracks.
    NoTracks,
    /// Two Info, two Tracks or two Cues.
    Duplicate,
    /// A value of the wrong size or range for its element.
    BadValue,
    /// A track with a missing or zero number, type, codec id or size.
    BadTrack,
    /// Two tracks with one number.
    DuplicateTrack,
    /// A block that is short, or names a track the file does not have, or a
    /// block before its cluster's Timecode.
    BadBlock,
    /// A lace whose sizes do not fit its payload.
    BadLace,
    /// A timestamp that does not fit 64 bits.
    Overflow,
    /// A Cue that points outside the file, at something that is not a
    /// Cluster, or at a track the file does not have.
    BadCue,
    /// Seeking in a file with no Cues.
    NoCues,
    /// More tracks, clusters, cues or frames than [`Limits`] allows.
    TooMany,
    /// Compressed or encrypted frames (ContentEncodings), which nothing here
    /// undoes.
    Unsupported,
}

/// The bounds a file is held to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub max_tracks: usize,
    pub max_clusters: usize,
    pub max_cues: usize,
    /// Frames in all, laced ones counted one by one.
    pub max_frames: u64,
    /// Frames in one laced block (at most 256 exist).
    pub max_lace: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_tracks: 128,
            max_clusters: 1 << 20,
            max_cues: 1 << 20,
            max_frames: 1 << 26,
            max_lace: 256,
        }
    }
}
