//! kaimix: the audio path between a decoder and a device (P6 plan §6.3 M-4,
//! "mixing, a volume per app", and M-5).
//!
//! Music at 44.1 kHz has to play on a 48 kHz device, next to a system sound,
//! each at its own volume. The pieces, in the order a stream meets them:
//!
//! 1. [`convert`]: i16, i24 (in an `i32`, or packed in three bytes) and f32.
//!    Everything between the first and the last conversion is f32 in
//!    -1.0..=1.0, interleaved.
//! 2. [`channels`]: mono to stereo, stereo to mono.
//! 3. [`resample`]: a polyphase windowed-sinc converter, any ratio between
//!    1:16 and 16:1, exact for rates given as integers (44100 to 48000 is the
//!    160/147 ratio, kept as that fraction, so it never drifts).
//! 4. [`volume`]: a gain per stream, changed by a linear ramp, and mute.
//! 5. [`mix`]: the streams summed with headroom and a soft clip.
//! 6. [`convert`] again, to the device's format, with TPDF dither going down
//!    to 16 bits.
//!
//! # Where it plugs in
//!
//! Nowhere yet. The first user is the sound path of `hda`'s stream: Music
//! (kaiaudio's decoded `i32` samples) goes through `convert::i16_to_f32` or
//! `i24_to_f32`, `channels`, a `Resampler` to the stream's rate (48000 or
//! 44100), a `Volume`, and with the system sounds into `mix::Mixer`, whose
//! f32 goes to `convert::f32_to_i16` for the buffer the controller reads. The
//! mixer's service or driver owns the state; this crate has none global.
//!
//! # Rules every function follows
//!
//! - It never panics and never allocates after construction. Only
//!   [`resample::Kernel::new`] and [`resample::Resampler::new`] allocate.
//! - A *parameter* that is NaN or infinite is an [`Error`]; a finite one out of
//!   range (a gain, a headroom, a seed) is clamped, and the docs say to what.
//! - A *sample* that is NaN or infinite is read as silence (0.0), and one past
//!   [`SAMPLE_LIMIT`] is held to it, so every output is finite.
//! - A buffer of the wrong length or not a whole number of frames is an
//!   [`Error`] and nothing is written.
//!
//! # Memory and work
//!
//! Per stream: a [`resample::Resampler`] holds a ring of `taps` frames and a
//! coefficient scratch of `taps` f32, `taps` = 64 when the rate does not fall
//! (44.1 to 48) and up to 1024 at 16:1 down. Stereo at 44.1 to 48 is
//! 64*2*4 + 64*4 = 768 bytes; the worst, 8 channels at 16:1 down, is 36 KiB.
//! All share one 32 KiB [`resample::Kernel`]. A [`volume::Volume`] is 40 bytes
//! and a [`mix::Mixer`] 4. Per output frame the resampler does `taps` table
//! lookups and `taps * channels` multiply-adds (about 130 and 128 for stereo
//! at 44.1 to 48); the mixer, the volume and the conversions do a few
//! operations per sample.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod channels;
pub mod convert;
pub mod mix;
pub mod resample;
pub mod volume;

/// A sample is held within +-this (1e6, 120 dB over full scale) and a NaN or
/// infinity is 0, so that no sum, product or filter of samples overflows.
pub const SAMPLE_LIMIT: f32 = 1.0e6;

/// A sample as every function reads it: finite and within [`SAMPLE_LIMIT`].
pub(crate) fn clean(x: f32) -> f32 {
    if x.is_finite() {
        x.clamp(-SAMPLE_LIMIT, SAMPLE_LIMIT)
    } else {
        0.0
    }
}

/// Why a call refused its arguments. Nothing was written when one is returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// A sample rate of 0, or one past [`resample::MAX_RATE`].
    Rate,
    /// A ratio that is not a number, is not positive, or is outside 1:16..16:1.
    Ratio,
    /// A parameter (a gain, a ratio) that is NaN or infinite.
    NotFinite,
    /// A channel count of 0 or past [`resample::MAX_CHANNELS`], or one a
    /// function does not do (the channel converters are mono and stereo).
    Channels,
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
            Error::Misaligned => "buffer is not a whole number of frames",
            Error::Length => "buffer lengths do not match",
            Error::TooManyStreams => "too many streams",
            Error::Flushed => "resampler was flushed",
        })
    }
}
