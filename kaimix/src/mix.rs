//! Mixing: several streams summed with headroom, then a soft clip.
//!
//! `out = soft_clip(headroom * (a + b + ...))`. The headroom is a fixed
//! linear gain (default 0.5, -6 dB, so two full-scale streams meet exactly at
//! full scale before the clip) and is the same whatever the number of streams,
//! so a stream's level never changes because another starts. The soft clip is
//! the identity up to [`KNEE`] (0.8), and above it bends smoothly towards
//! 1.0 (`k + (1-k) z/(1+z)`, z the excess in units of 1-k): the slope is
//! continuous at the knee, the curve is monotonic, never reaches 1.0 and
//! never leaves -1..1, whatever the sum.
//!
//! No state: the memory is the 4-byte config; the work is one add a stream and
//! one division where the sum passes the knee, per sample.

use crate::Error;

/// The most streams one call mixes.
pub const MAX_STREAMS: usize = 16;
/// Where the soft clip starts to bend.
pub const KNEE: f32 = 0.8;
/// A sum past this is read as this, so the clip's arithmetic stays finite.
const HUGE: f32 = crate::SAMPLE_LIMIT * MAX_STREAMS as f32;

/// The soft clip alone: identity within +-[`KNEE`], then towards +-1.
pub fn soft_clip(x: f32) -> f32 {
    if x.is_nan() {
        return 0.0;
    }
    let a = x.abs().min(HUGE);
    if a <= KNEE {
        return x;
    }
    let z = (a - KNEE) / (1.0 - KNEE);
    let y = KNEE + (1.0 - KNEE) * z / (1.0 + z);
    // A sum large enough to round to 1.0 is held just under it.
    let y = y.min(1.0 - f32::EPSILON / 2.0);
    if x < 0.0 { -y } else { y }
}

/// What a mix did.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mixed {
    /// The largest |sum x headroom| before the clip.
    pub peak: f32,
    /// Samples past the knee, which the clip bent.
    pub bent: usize,
    /// Input samples that were NaN or infinite, read as 0.
    pub silenced: usize,
}

/// The mixer's config: the headroom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mixer {
    headroom: f32,
}

impl Default for Mixer {
    fn default() -> Mixer {
        Mixer { headroom: 0.5 }
    }
}

impl Mixer {
    /// A mixer whose headroom is `headroom`, linear: 0.5 is -6 dB. NaN or
    /// infinite is [`Error::NotFinite`]; otherwise it is clamped to 0.0..=1.0 (and is 0 under 1e-30).
    pub fn new(headroom: f32) -> Result<Mixer, Error> {
        if !headroom.is_finite() {
            return Err(Error::NotFinite);
        }
        let h = headroom.clamp(0.0, 1.0);
        Ok(Mixer {
            headroom: if h < crate::MIN_GAIN { 0.0 } else { h },
        })
    }

    /// The headroom in use.
    pub fn headroom(&self) -> f32 {
        self.headroom
    }

    /// Mix `inputs` (up to [`MAX_STREAMS`], none needed: the output is then
    /// silence) into `out`. Every input must be as long as `out`
    /// ([`Error::Length`]); more than the cap is [`Error::TooManyStreams`].
    /// Nothing is written on an error.
    pub fn mix(&self, inputs: &[&[f32]], out: &mut [f32]) -> Result<Mixed, Error> {
        if inputs.len() > MAX_STREAMS {
            return Err(Error::TooManyStreams);
        }
        if inputs.iter().any(|i| i.len() != out.len()) {
            return Err(Error::Length);
        }
        let mut m = Mixed::default();
        for (n, o) in out.iter_mut().enumerate() {
            let mut sum = 0.0f32;
            for i in inputs {
                let s = i[n];
                if !s.is_finite() {
                    m.silenced += 1;
                }
                sum += crate::clean(s);
            }
            let v = sum * self.headroom;
            m.peak = m.peak.max(v.abs().min(HUGE));
            if v.abs() > KNEE {
                m.bent += 1;
            }
            *o = crate::flush_tiny(soft_clip(v));
        }
        Ok(m)
    }
}
