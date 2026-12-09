//! kaiaudio: Ogg Vorbis, FLAC, WAVE and AIFF to interleaved PCM, with tags and
//! duration, under ceilings (P6 plan M-5, the host half).
//!
//! [`decode`] sniffs the container (`OggS`, `fLaC`, `RIFF`/`RIFX`/`RF64` +
//! `WAVE`, `FORM` + `AIFF`/`AIFC`), checks the bytes and the
//! header against [`Limits`] before any sample is made, and refuses a file that
//! lies about itself: a header past a ceiling, a stream cut short, a FLAC whose
//! `STREAMINFO` count is not what the frames hold. The header packets are
//! walked first, field for field as the codec will read them, so that no length
//! or count in a lying file reaches an allocation, a loop or a panic inside
//! claxon or lewton.
//!
//! A codec panic is not meant to be reachable. The workspace builds with
//! `panic = "abort"`, so outside tests a panic ends the process, and the sealed
//! codec process treats that as a refusal of the file. [`Error::Codec`] is what
//! a *test* build (which unwinds) sees, and the hostile tests assert it never
//! comes back.
//!
//! Samples are `i32`, interleaved, at the stream's own depth ([`Audio::bits`]):
//! a FLAC, WAVE or AIFF at 8 to 32 bits is bit-exact; Vorbis is decoded to 16
//! bits; float WAVE and AIFC are 32-bit integers (`x * 2^31`, clamped). WAVE
//! and AIFF have no codec, so [`Limits::max_frame`] does not apply to them; the
//! rest of [`Limits`] does, and each chunk size is checked against the file
//! before anything is made. See `wav.rs` and `aiff.rs` for what is accepted.
//!
//! [`gain`] turns the ReplayGain and R128 tags into a linear factor.
//!
//! Opus is not here: no Opus decoder under the free licence class (MIT,
//! Apache, BSD, ISC, zlib) exists yet.

mod aiff;
mod chunk;
mod flac;
pub mod gain;
mod vguard;
mod vorbis;
mod wav;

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
    /// channel. For Vorbis, `channels << log2(long window)` must also stay under
    /// 65536 (lewton's residue type 2 sizes a `u16` from it), so 8 channels at
    /// the largest window (8192) are refused. For FLAC the header's block size
    /// is checked first, but a frame's own header is only checked once claxon
    /// has made the block (at most 65535 x 8 samples, 2 MiB, whatever this is).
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
    Wav,
    Aiff,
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
    /// WAVE's channel mask (`WAVE_FORMAT_EXTENSIBLE`), bit n for speaker n,
    /// when the file gave a non-zero one; its bit count is `channels`.
    pub channel_mask: Option<u32>,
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
    /// None of the containers above at the start, an Ogg stream that is not
    /// Vorbis (Opus, Theora, Speex), or a RIFF or FORM that is not WAVE or
    /// AIFF/AIFC.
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
            Error::Unsupported => f.write_str("not Ogg Vorbis, FLAC, WAVE or AIFF"),
            Error::TooBig(what) => write!(f, "over the ceiling on {what}"),
            Error::Truncated => f.write_str("the file is cut short"),
            Error::Bad(why) => write!(f, "malformed: {why}"),
            Error::Codec => f.write_str("the decoder failed on this file"),
        }
    }
}

impl std::error::Error for Error {}

/// Decodes `bytes`, Ogg Vorbis, FLAC, WAVE or AIFF, under `limits`.
pub fn decode(bytes: &[u8], limits: &Limits) -> Result<Audio, Error> {
    if bytes.len() > limits.max_bytes {
        return Err(Error::TooBig("file bytes"));
    }
    let run = || match bytes {
        [b'f', b'L', b'a', b'C', ..] => flac::decode(bytes, limits),
        [b'O', b'g', b'g', b'S', ..] => vorbis::decode(bytes, limits),
        [b'R', b'I', b'F', b'F' | b'X', ..] | [b'R', b'F', b'6', b'4', ..] => {
            wav::decode(bytes, limits)
        }
        [b'F', b'O', b'R', b'M', ..] => aiff::decode(bytes, limits),
        _ => Err(Error::Unsupported),
    };
    // The codecs are not meant to panic on bad input; a panic is a refusal, not
    // a crash.
    catch_unwind(AssertUnwindSafe(run)).unwrap_or(Err(Error::Codec))
}

/// Room for `add` more samples in `v`, within [`Limits::max_samples`]: growth is
/// by doubling but never past the ceiling, and a failed allocation is a
/// refusal, not an abort.
pub(crate) fn make_room(v: &mut Vec<i32>, add: usize, limits: &Limits) -> Result<(), Error> {
    let need = v.len().saturating_add(add);
    if need as u64 > limits.max_samples {
        return Err(Error::TooBig("total samples"));
    }
    if need > v.capacity() {
        let target = need
            .max(v.capacity().saturating_mul(2))
            .min(limits.max_samples as usize);
        v.try_reserve_exact(target - v.len())
            .map_err(|_| Error::TooBig("total samples"))?;
    }
    Ok(())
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

/// A float sample as the 32-bit integer `round(clamp(x, -1, 1) * 2^31)` (the
/// top of the range, 2^31, is held at `i32::MAX`); NaN is 0.
pub(crate) fn float_to_i32(x: f64) -> i32 {
    if x.is_nan() {
        return 0;
    }
    (x.clamp(-1.0, 1.0) * 2_147_483_648.0)
        .round()
        .clamp(-2_147_483_648.0, 2_147_483_647.0) as i32
}
