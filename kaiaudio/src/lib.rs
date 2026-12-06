//! kaiaudio: Ogg Vorbis and FLAC to interleaved PCM, with tags and duration,
//! under ceilings (P6 plan M-5, the host half).
//!
//! [`decode`] sniffs the container (`OggS` or `fLaC`), checks the bytes and the
//! header against [`Limits`] before any sample is made, and refuses a file that
//! lies about itself: a header past a ceiling, a stream cut short, a FLAC whose
//! `STREAMINFO` count is not what the frames hold. Nothing here panics on bad
//! input; a panic inside a codec is caught and reported as [`Error::Codec`].
//!
//! Samples are `i32`, interleaved, at the stream's own depth ([`Audio::bits`]):
//! a FLAC at 16 or 24 bits is bit-exact; Vorbis is decoded to 16 bits.
//!
//! Opus is not here: no Opus decoder under the free licence class (MIT,
//! Apache, BSD, ISC, zlib) exists yet.

mod flac;
mod vguard;
mod vorbis;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

/// Ceilings, checked before a stream is allocated for and again as it decodes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The whole file, in bytes.
    pub max_bytes: usize,
    /// Channels per frame.
    pub max_channels: u16,
    /// Frames per second.
    pub max_rate: u32,
    /// One codec frame (a FLAC block, a Vorbis long window), in samples per
    /// channel.
    pub max_frame: u32,
    /// Everything decoded, counted over all channels (frames x channels). Each
    /// is four bytes of output.
    pub max_samples: u64,
    /// Tags kept; further tags are dropped.
    pub max_tags: usize,
    /// One tag's key and value together, in bytes; a longer tag is dropped.
    pub max_tag_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_bytes: 256 << 20,
            max_channels: 8,
            max_rate: 192_000,
            max_frame: 65_535,
            max_samples: 1 << 27,
            max_tags: 1000,
            max_tag_bytes: 64 << 10,
        }
    }
}

/// Which codec a file held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Flac,
    Vorbis,
}

/// A tag: the key upper-cased (as Vorbis comments compare), the value as is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    pub key: String,
    pub value: String,
}

/// A decoded file.
#[derive(Clone, Debug)]
pub struct Audio {
    pub format: Format,
    pub channels: u16,
    pub rate: u32,
    /// Bits per sample of the source: samples span `-2^(bits-1) ..= 2^(bits-1)-1`.
    pub bits: u8,
    /// Interleaved: frame 0 channel 0, frame 0 channel 1, ...
    pub samples: Vec<i32>,
    pub vendor: Option<String>,
    pub tags: Vec<Tag>,
}

impl Audio {
    /// Samples per channel.
    pub fn frames(&self) -> u64 {
        match self.channels {
            0 => 0,
            n => self.samples.len() as u64 / u64::from(n),
        }
    }

    /// How long it plays, to the nanosecond.
    pub fn duration(&self) -> Duration {
        let frames = self.frames();
        let rate = u64::from(self.rate.max(1));
        Duration::new(
            frames / rate,
            ((frames % rate) * 1_000_000_000 / rate) as u32,
        )
    }

    /// The first tag named `key` (any case).
    pub fn tag(&self, key: &str) -> Option<&str> {
        self.tags
            .iter()
            .find(|t| t.key.eq_ignore_ascii_case(key))
            .map(|t| t.value.as_str())
    }
}

/// Why a file was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// Neither `OggS` nor `fLaC` at the start, or an Ogg stream that is not
    /// Vorbis (Opus, Theora, Speex).
    Unsupported,
    /// A ceiling in [`Limits`], named.
    TooBig(&'static str),
    /// The file ends inside a header or a frame, or before the count its
    /// header gave.
    Truncated,
    /// A header that breaks its format, or says one thing and the data another.
    Bad(String),
    /// A decoder panicked; the file is refused.
    Codec,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Error::Unsupported => f.write_str("not Ogg Vorbis or FLAC"),
            Error::TooBig(what) => write!(f, "over the ceiling on {what}"),
            Error::Truncated => f.write_str("the file is cut short"),
            Error::Bad(why) => write!(f, "malformed: {why}"),
            Error::Codec => f.write_str("the decoder failed on this file"),
        }
    }
}

impl std::error::Error for Error {}

/// Decodes `bytes`, Ogg Vorbis or FLAC, under `limits`.
pub fn decode(bytes: &[u8], limits: &Limits) -> Result<Audio, Error> {
    if bytes.len() > limits.max_bytes {
        return Err(Error::TooBig("file bytes"));
    }
    let run = || match bytes {
        [b'f', b'L', b'a', b'C', ..] => flac::decode(bytes, limits),
        [b'O', b'g', b'g', b'S', ..] => vorbis::decode(bytes, limits),
        _ => Err(Error::Unsupported),
    };
    // The codecs are not meant to panic on bad input; a panic is a refusal, not
    // a crash.
    catch_unwind(AssertUnwindSafe(run)).unwrap_or(Err(Error::Codec))
}

/// Keeps `(key, value)` as a [`Tag`] if the ceilings allow.
pub(crate) fn keep_tag(tags: &mut Vec<Tag>, key: &str, value: &str, limits: &Limits) {
    if tags.len() >= limits.max_tags || key.len() + value.len() > limits.max_tag_bytes {
        return;
    }
    tags.push(Tag {
        key: key.to_ascii_uppercase(),
        value: value.to_owned(),
    });
}
