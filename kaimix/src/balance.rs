//! A stereo balance control, -100 (left) to +100 (right), with a pan law.
//!
//! Balance goes after [`crate::volume::Volume`] in a stream's path (the volume
//! sets how loud, the balance where), and is changed the way the volume is: a
//! change moves the two side gains in a straight line over `ramp` frames, so
//! it never clicks, and one made mid-ramp starts from where the gains are. The
//! ramp is at least [`MIN_RAMP`] frames (the volume's 256, 5.3 ms at 48 kHz).
//!
//! # The law
//!
//! `position` is -100..=+100 (a value outside is clamped), mapped to an angle
//! `a` from 0 (hard left) to pi/2 (hard right); the left gain is `cos a` and
//! the right `sin a`. That is constant power: `l^2 + r^2 = 1` at every
//! position, so a sound moved across does not get louder or quieter. At the
//! centre each side is 0.7071 (-3 dB), hard left is 1.0 on the left and 0 on
//! the right, hard right the reverse. [`PanLaw::UnityCentre`] is the caller's
//! other choice: both gains scaled by sqrt 2 and held to 1.0, so the centre is
//! 0 dB on each side (a stereo file is unchanged at the centre), a position
//! off the centre leaves the nearer side at 1.0 and takes only the far side
//! down, and the power is no longer constant (up to +3 dB around the centre).
//! No gain is above 1.0 in either law, so balance never makes a sample louder.
//!
//! The constant power holds for a position that stays put. The ramp is linear
//! in the gains (as the volume's is), so a move across the full width, -100 to
//! +100, passes through (0.5, 0.5) halfway: the power dips by at most 3 dB
//! mid-ramp, and is back at 1 when the ramp ends.
//!
//! # Channels
//!
//! Balance applies to the front left and right only, channels 0 and 1 of each
//! frame. A mono stream (1 channel) has no sides and passes at unity; with
//! more than two channels (up to [`crate::resample::MAX_CHANNELS`]) channels 2
//! and up pass at unity. The ramp runs the same whatever the count. Every
//! sample is read as the crate docs say (NaN and infinity are 0, held to
//! [`crate::SAMPLE_LIMIT`], a subnormal is 0), on every channel.
//!
//! 48 bytes of state; two multiplies a stereo frame.

use crate::Error;
use crate::volume::{MAX_RAMP, MIN_RAMP};

/// The furthest position left.
pub const MIN_POSITION: i32 = -100;
/// The furthest position right.
pub const MAX_POSITION: i32 = 100;

/// The curve of the two side gains over the position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanLaw {
    /// Constant power, -3 dB on each side at the centre.
    ConstantPower,
    /// 0 dB on each side at the centre; the nearer side stays at 1.0.
    UnityCentre,
}

/// The (left, right) gains for `position` under `law`: finite, 0..=1, and 0
/// where they would be under 1e-30.
fn gains(position: i32, law: PanLaw) -> (f32, f32) {
    let p = position.clamp(MIN_POSITION, MAX_POSITION);
    let angle = (p - MIN_POSITION) as f32 / (MAX_POSITION - MIN_POSITION) as f32
        * core::f32::consts::FRAC_PI_2;
    if p == 0 && law == PanLaw::UnityCentre {
        return (1.0, 1.0);
    }
    let (l, r) = match p {
        MIN_POSITION => (1.0, 0.0),
        MAX_POSITION => (0.0, 1.0),
        0 => (
            core::f32::consts::FRAC_1_SQRT_2,
            core::f32::consts::FRAC_1_SQRT_2,
        ),
        _ => (libm::cosf(angle), libm::sinf(angle)),
    };
    let scale = match law {
        PanLaw::ConstantPower => 1.0,
        PanLaw::UnityCentre => core::f32::consts::SQRT_2,
    };
    let tidy = |g: f32| {
        let g = (g * scale).clamp(0.0, 1.0);
        if g < crate::MIN_GAIN { 0.0 } else { g }
    };
    (tidy(l), tidy(r))
}

/// One stream's balance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Balance {
    channels: usize,
    law: PanLaw,
    ramp: u32,
    position: i32,
    current: (f32, f32),
    target: (f32, f32),
    start: (f32, f32),
    left: u32,
}

impl Balance {
    /// A balance at `position` (clamped to -100..=+100) for `channels`
    /// interleaved channels (1 to [`crate::resample::MAX_CHANNELS`]), under
    /// `law`, ramping over `ramp` frames (clamped to
    /// [`MIN_RAMP`]..=[`MAX_RAMP`]). It starts at `position`, not ramping. 0 or
    /// too many channels is [`Error::Channels`].
    pub fn new(channels: usize, position: i32, law: PanLaw, ramp: u32) -> Result<Balance, Error> {
        if channels == 0 || channels > crate::resample::MAX_CHANNELS {
            return Err(Error::Channels);
        }
        let p = position.clamp(MIN_POSITION, MAX_POSITION);
        let g = gains(p, law);
        Ok(Balance {
            channels,
            law,
            ramp: ramp.clamp(MIN_RAMP, MAX_RAMP),
            position: p,
            current: g,
            target: g,
            start: g,
            left: 0,
        })
    }

    /// The position now (the one last set, clamped; mid-ramp the gains are
    /// still on their way).
    pub fn position(&self) -> i32 {
        self.position
    }

    /// The (left, right) gains now, between the old and the new mid-ramp.
    pub fn current(&self) -> (f32, f32) {
        self.current
    }

    /// The (left, right) gains the balance is going to.
    pub fn target(&self) -> (f32, f32) {
        self.target
    }

    /// Ramp to `position`, clamped to -100..=+100 (-101 is -100, +101 is
    /// +100). A change made while a ramp runs starts from the gains as they
    /// are, so they never jump.
    pub fn set_position(&mut self, position: i32) {
        self.position = position.clamp(MIN_POSITION, MAX_POSITION);
        self.target = gains(self.position, self.law);
        self.start = self.current;
        self.left = if self.current == self.target {
            0
        } else {
            self.ramp
        };
    }

    /// Apply the balance to interleaved `buf` in place, advancing the ramp a
    /// frame at a time. [`Error::Misaligned`] if `buf` is not whole frames
    /// (nothing is changed). Samples are read as the module docs say and the
    /// products are never subnormal.
    pub fn apply(&mut self, buf: &mut [f32]) -> Result<(), Error> {
        if !buf.len().is_multiple_of(self.channels) {
            return Err(Error::Misaligned);
        }
        for frame in buf.chunks_exact_mut(self.channels) {
            if self.left > 0 {
                self.left -= 1;
                // As the volume does: from the target by the fraction left, so
                // the last frame lands exactly and nothing adds up on the way.
                let f = self.left as f32 / self.ramp as f32;
                self.current = (
                    self.target.0 + (self.start.0 - self.target.0) * f,
                    self.target.1 + (self.start.1 - self.target.1) * f,
                );
            }
            for (i, s) in frame.iter_mut().enumerate() {
                let g = match (self.channels, i) {
                    (1, _) => 1.0,
                    (_, 0) => self.current.0,
                    (_, 1) => self.current.1,
                    _ => 1.0,
                };
                *s = crate::flush_tiny(crate::clean(*s) * g);
            }
        }
        Ok(())
    }
}
