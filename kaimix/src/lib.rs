//! kaimix: the audio path between a decoder and a device (P6 plan §6.3 M-4,
//! "mixing, a volume per app", and M-5).
//!
//! Music at 44.1 kHz has to play on a 48 kHz device, next to a system sound,
//! each at its own volume. The pieces, in the order a stream meets them:
//!
//! 1. [`convert`]: i16, i24 (in an `i32`, or packed in three bytes), an `i32`
//!    at any source depth (`i32_to_f32`) and f32. Everything between the first
//!    and the last conversion is f32 in -1.0..=1.0, interleaved.
//! 2. [`channels`]: mono to stereo, stereo to mono.
//! 3. [`resample`]: a polyphase windowed-sinc converter, any ratio between
//!    1:16 and 16:1, exact for rates given as integers (44100 to 48000 is the
//!    160/147 ratio, kept as that fraction, so it never drifts).
//! 4. [`volume`]: a gain per stream, changed by a linear ramp, and mute.
//! 5. [`balance`]: a stereo balance, -100 to +100, after the volume.
//! 6. [`mix`]: the streams summed with headroom and a soft clip.
//! 7. [`convert`] again, to the device's format, with TPDF dither going down
//!    to 16 bits.
//!
//! # Where it plugs in
//!
//! Nowhere yet. The first user is the sound path of `hda`'s stream: Music
//! (kaiaudio's decoded `i32` samples, at the source's own depth: 8, 12, 16, 20
//! or 24 bits, `Audio::bits`) goes through `convert::i32_to_f32` with that
//! depth, `channels`, a `Resampler` to the stream's rate (48000 or 44100; the
//! same rate is a copy), a `Volume`, a `balance::Balance`, and with the system sounds into
//! `mix::Mixer`, whose f32 goes to `convert::f32_to_i16` for the buffer the
//! controller reads. The mixer's service or driver owns the state; this crate
//! has none global.
//!
//! # Rules every function follows
//!
//! - It never panics and never allocates after construction. Only
//!   [`resample::Kernel::new`], [`resample::Resampler::new`] and
//!   [`resample::Resampler::with_ratio`] allocate.
//! - A *parameter* that is NaN or infinite is an [`Error`]; a finite one out of
//!   range (a gain, a headroom, a seed) is clamped, and the docs say to what.
//! - A *sample* that is NaN or infinite is read as silence (0.0), one past
//!   [`SAMPLE_LIMIT`] is held to it, and one under `f32::MIN_POSITIVE` (a
//!   subnormal, which costs microcode on many cores) is 0, so every output is
//!   finite and the work per frame does not depend on the data. The one
//!   exception is the integer converters' *input*: `f32_to_i16` and
//!   `f32_to_i24` read samples this way too (an infinity is 0, not full scale).
//! - A buffer of the wrong length or not a whole number of frames is an
//!   [`Error`] and nothing is written.
//!
//! # Channel order
//!
//! A frame's channels are in the WAVE, SMPTE and FLAC order: channels 0 and 1
//! are front left and front right (a stereo stream is left, right). Nothing
//! here reads a channel's meaning except [`balance::Balance`], which acts on
//! those two.
//!
//! # Memory and work
//!
//! Per stream: a [`resample::Resampler`] holds a ring of `taps` frames and a
//! coefficient scratch of `taps` f32, `taps` = 64 when the rate does not fall
//! (44.1 to 48) and up to 1024 at 16:1 down. Stereo at 44.1 to 48 is
//! 64*2*4 + 64*4 = 768 bytes; the worst, 8 channels at 16:1 down, is 36 KiB.
//! All share one 32 KiB [`resample::Kernel`]. A [`volume::Volume`] is 40 bytes,
//! a [`balance::Balance`] 48 and a [`mix::Mixer`] 4. Per output frame the resampler does `taps` table
//! lookups and `taps * channels` multiply-adds (64 and 128 for stereo at 44.1
//! to 48); equal rates are a copy with no ring or table at all. The mixer, the
//! volume and the conversions do a few operations per sample.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod balance;
pub mod channels;
pub mod convert;
pub mod mix;
pub mod resample;
pub mod volume;

/// A sample is held within +-this (1e6, 120 dB over full scale) and a NaN or
/// infinity is 0, so that no sum, product or filter of samples overflows.
pub const SAMPLE_LIMIT: f32 = 1.0e6;

/// A sample as every function reads it: finite, within [`SAMPLE_LIMIT`], and 0
/// if it is a subnormal (or smaller than `f32::MIN_POSITIVE` at all).
pub(crate) fn clean(x: f32) -> f32 {
    if x.is_finite() {
        flush_tiny(x.clamp(-SAMPLE_LIMIT, SAMPLE_LIMIT))
    } else {
        0.0
    }
}

/// 0 for a value too small to be a normal float: subnormals are slow on many
/// cores, and nothing audible lives there.
pub(crate) fn flush_tiny(x: f32) -> f32 {
    if x.abs() < f32::MIN_POSITIVE { 0.0 } else { x }
}

/// A gain below this (-600 dB) is 0, so no gain makes a subnormal.
pub(crate) const MIN_GAIN: f32 = 1.0e-30;

/// Why a call refused its arguments. Nothing was written when one is returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// A sample rate of 0, or one past [`resample::MAX_RATE`].
    Rate,
    /// A ratio that is zero, negative or outside 1:16..16:1 (a NaN or infinite
    /// one is [`Error::NotFinite`]).
    Ratio,
    /// A parameter (a gain, a ratio, a decibel value) that is NaN or infinite.
    /// (`db_to_gain(-inf)` is the one exception: 0, silence.)
    NotFinite,
    /// A channel count of 0 or past [`resample::MAX_CHANNELS`] (the resampler
    /// and the volume), or one a function does not do (the channel converters
    /// are mono and stereo).
    Channels,
    /// A sample depth of 0 or past 32 bits.
    Depth,
    /// A buffer that is not a whole number of frames (or of 3-byte samples).
    Misaligned,
    /// Input and output buffers whose lengths do not match what the call
    /// needs.
    Length,
    /// More streams than [`mix::MAX_STREAMS`].
    TooManyStreams,
    /// The resampler was flushed; `reset` it before more input.
    Flushed,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Error::Rate => "sample rate is 0 or too high",
            Error::Ratio => "ratio is not between 1:16 and 16:1",
            Error::NotFinite => "parameter is not finite",
            Error::Channels => "unsupported channel count",
            Error::Depth => "sample depth is 0 or past 32 bits",
            Error::Misaligned => "buffer is not a whole number of frames",
            Error::Length => "buffer lengths do not match",
            Error::TooManyStreams => "too many streams",
            Error::Flushed => "resampler was flushed",
        })
    }
}
