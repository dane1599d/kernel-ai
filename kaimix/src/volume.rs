//! A gain per stream, changed by a ramp, and mute.
//!
//! A change of gain, or of mute, moves the gain to its new value in a straight
//! line over `ramp` frames (a step of at most `MAX_GAIN / ramp` a frame), the
//! same for every channel of a frame. A change made while a ramp runs starts
//! from where the gain is, so the gain never jumps. Mute is a ramp to 0 that
//! remembers the level: unmuting ramps back to it. The ramp is at least
//! [`MIN_RAMP`] frames, 256: 5.3 ms at 48 kHz, 1.3 ms at 192 kHz. A ramp is
//! only click-free if it is long enough for the ear (a full-scale mute over
//! under about 2 ms ticks), so a caller at a high rate passes more frames;
//! 10 ms is 480 at 48 kHz. The gain is 0 below 1e-30 (so no product is
//! subnormal).
//!
//! 40 bytes of state; one multiply a sample.

use crate::Error;

/// The highest gain: +12 dB.
pub const MAX_GAIN: f32 = 4.0;
/// The shortest ramp, in frames: 5.3 ms at 48 kHz.
pub const MIN_RAMP: u32 = 256;
/// The longest ramp, in frames.
pub const MAX_RAMP: u32 = 1 << 20;

/// Linear gain from decibels, clamped to 0.0..=[`MAX_GAIN`], and 0 below 1e-30.
/// -inf dB is 0 (silence, the one infinity that is a value); NaN and +inf are
/// [`Error::NotFinite`], as for `set_gain`.
pub fn db_to_gain(db: f32) -> Result<f32, Error> {
    if db.is_nan() || db == f32::INFINITY {
        return Err(Error::NotFinite);
    }
    if db == f32::NEG_INFINITY {
        return Ok(0.0);
    }
    Ok(tidy(
        libm::powf(10.0, db.min(40.0) / 20.0).clamp(0.0, MAX_GAIN),
    ))
}

/// A gain held to 0..=[`MAX_GAIN`], and 0 if it is under 1e-30.
fn tidy(g: f32) -> f32 {
    let g = g.clamp(0.0, MAX_GAIN);
    if g < crate::MIN_GAIN { 0.0 } else { g }
}

/// One stream's gain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Volume {
    channels: usize,
    level: f32,
    muted: bool,
    ramp: u32,
    current: f32,
    target: f32,
    start: f32,
    left: u32,
}

impl Volume {
    /// A volume at `gain` (clamped to 0..=[`MAX_GAIN`], 0 under 1e-30) for
    /// `channels` interleaved channels (1 to [`crate::resample::MAX_CHANNELS`]),
    /// ramping over `ramp` frames (clamped to [`MIN_RAMP`]..=[`MAX_RAMP`]). It
    /// starts at `gain`, not ramping. A NaN or infinite gain is
    /// [`Error::NotFinite`]; 0 or too many channels [`Error::Channels`].
    pub fn new(channels: usize, gain: f32, ramp: u32) -> Result<Volume, Error> {
        if channels == 0 || channels > crate::resample::MAX_CHANNELS {
            return Err(Error::Channels);
        }
        if !gain.is_finite() {
            return Err(Error::NotFinite);
        }
        let g = tidy(gain);
        Ok(Volume {
            channels,
            level: g,
            muted: false,
            ramp: ramp.clamp(MIN_RAMP, MAX_RAMP),
            current: g,
            target: g,
            start: g,
            left: 0,
        })
    }

    /// The gain now (mid-ramp it is between the old and the new).
    pub fn current(&self) -> f32 {
        self.current
    }

    /// The level the volume is going to (0 while muted).
    pub fn target(&self) -> f32 {
        self.target
    }

    /// Whether the volume is muted.
    pub fn muted(&self) -> bool {
        self.muted
    }

    fn aim(&mut self, target: f32) {
        self.target = target;
        self.start = self.current;
        self.left = if self.current == target { 0 } else { self.ramp };
    }

    /// Ramp to `gain`: NaN or infinite is [`Error::NotFinite`], otherwise it
    /// is clamped to 0..=[`MAX_GAIN`]. While muted the level is kept for the
    /// unmute and the gain stays 0.
    pub fn set_gain(&mut self, gain: f32) -> Result<(), Error> {
        if !gain.is_finite() {
            return Err(Error::NotFinite);
        }
        self.level = tidy(gain);
        if !self.muted {
            self.aim(self.level);
        }
        Ok(())
    }

    /// Mute (ramp to 0) or unmute (ramp back to the level).
    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        self.aim(if muted { 0.0 } else { self.level });
    }

    /// Apply the gain to interleaved `buf` in place, advancing the ramp a
    /// frame at a time. [`Error::Misaligned`] if `buf` is not whole frames
    /// (nothing is changed). Samples are read as the crate docs say (NaN and
    /// infinity are 0, held to [`crate::SAMPLE_LIMIT`]) and the products are
    /// never subnormal.
    pub fn apply(&mut self, buf: &mut [f32]) -> Result<(), Error> {
        if !buf.len().is_multiple_of(self.channels) {
            return Err(Error::Misaligned);
        }
        for frame in buf.chunks_exact_mut(self.channels) {
            if self.left > 0 {
                self.left -= 1;
                // From the start's end to the target by the fraction left: the
                // last frame lands exactly, and nothing adds up on the way.
                self.current = self.target
                    + (self.start - self.target) * (self.left as f32 / self.ramp as f32);
            }
            for s in frame {
                *s = crate::flush_tiny(crate::clean(*s) * self.current);
            }
        }
        Ok(())
    }
}
