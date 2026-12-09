//! Sample-rate conversion: a polyphase windowed-sinc resampler.
//!
//! The kernel is a Kaiser-windowed sinc ([`Kernel`], built once, 32 KiB,
//! shared by `Arc`): [`HALF`] = 32 zero crossings on each side, beta 8, its
//! cutoff at 0.92 of the Nyquist rate of the slower side. A tap's coefficient
//! is read from the table at [`OVERSAMPLE`] = 256 points a zero crossing and
//! linearly interpolated; the 2 x 32 coefficients of one output frame are then
//! scaled to sum to 1, so a constant stays a constant (DC gain exactly 1)
//! whatever the position.
//!
//! The position is a fraction of input frames, `whole + num/den`, kept in
//! integers. Rates given as integers are reduced by their gcd (44100 to 48000
//! is 147/160), so the position never drifts however long the stream runs.
//! When the rate falls the kernel is stretched by the ratio so that nothing
//! above the output's Nyquist rate gets through: `taps` = 2 * ceil(32 / c),
//! where c = min(1, out/in), so 64 up to 1024 (at 16:1 down).
//!
//! Measured (tests/resample.rs): 44.1 to 48 kHz, a sweep from 100 Hz to 17 kHz
//! against the ideal chirp: error below -85 dB rms (-92.7 measured), leaving
//! out the 64 frames at each end where the chirp is cut; a 10 kHz tone's image
//! (13.9 kHz, folded) below -95 dB (-98.3); 48 to 44.1 kHz, tones of 22.6 and
//! 23 kHz, above the output's Nyquist rate, come out as aliases below -80 dB
//! (-84.8). The passband is flat to 0.84 of Nyquist within 0.01 dB; between
//! 0.84 and 1.0 it falls away, and a tone there is neither kept nor
//! rejected.
//!
//! The signal is not delayed: output frame n is the input at time
//! n * in_rate / out_rate, with silence before the first frame; the first
//! output waits for `taps / 2 + 1` input frames to be read, which is a delay of
//! work, not of time. [`Resampler::flush`] reads silence after the last frame
//! until every output frame at a time before the end of the input is made, so
//! an input of N frames gives exactly ceil(N * out / in) frames.
//!
//! Equal rates (a ratio of 1, however it is given) are a copy: no filter, no
//! ring, no table, nothing lost above 0.84 of Nyquist, `taps()` is 0, and the
//! samples are read as the crate docs say. A 48 kHz stream on a 48 kHz device
//! is therefore bit-exact.

use crate::Error;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

/// Zero crossings of the sinc on each side of the centre, at ratios up to 1.
pub const HALF: usize = 32;
/// Table points a zero crossing.
pub const OVERSAMPLE: usize = 256;
/// The most channels one resampler takes.
pub const MAX_CHANNELS: usize = 8;
/// The highest sample rate accepted, in Hz.
pub const MAX_RATE: u32 = 768_000;
/// The largest ratio, either way: 16:1 and 1:16.
pub const MAX_RATIO: u32 = 16;
/// The cutoff of the prototype, as a fraction of the slower side's Nyquist rate.
const CUTOFF: f64 = 0.92;
const BETA: f64 = 8.0;
/// Denominator of a ratio given as a float (`Resampler::with_ratio`).
const FLOAT_DEN: u64 = 1 << 24;

/// The windowed-sinc table, `HALF * OVERSAMPLE + 1` f32 (32 KiB). Build one
/// and share it between every resampler.
pub struct Kernel {
    table: Vec<f32>,
}

fn bessel_i0(x: f64) -> f64 {
    // The power series; beta is 8, so 40 terms are far past f64's precision.
    let q = x * x / 4.0;
    let (mut term, mut sum) = (1.0, 1.0);
    for k in 1..60 {
        term *= q / (k * k) as f64;
        sum += term;
    }
    sum
}

impl Kernel {
    /// Build the table: `p(x) = 0.92 sinc(0.92 x) kaiser(x / 32)` for x in 0..=32.
    pub fn new() -> Arc<Kernel> {
        let n = HALF * OVERSAMPLE + 1;
        let norm = bessel_i0(BETA);
        let table = (0..n)
            .map(|i| {
                let x = i as f64 / OVERSAMPLE as f64;
                let y = CUTOFF * x;
                let sinc = if y == 0.0 {
                    1.0
                } else {
                    libm::sin(core::f64::consts::PI * y) / (core::f64::consts::PI * y)
                };
                let r = x / HALF as f64;
                let w = bessel_i0(BETA * libm::sqrt((1.0 - r * r).max(0.0))) / norm;
                (CUTOFF * sinc * w) as f32
            })
            .collect();
        Arc::new(Kernel { table })
    }

    /// The prototype at `x` zero crossings from the centre (0 past [`HALF`]).
    fn at(&self, x: f32) -> f32 {
        let p = x * OVERSAMPLE as f32;
        let i = p as usize;
        if i >= HALF * OVERSAMPLE {
            return 0.0;
        }
        let f = p - i as f32;
        let (a, b) = (self.table[i], self.table[i + 1]);
        a + (b - a) * f
    }
}

/// What a call did, in frames.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    /// Input frames taken.
    pub read: usize,
    /// Output frames made.
    pub written: usize,
}

/// One stream's converter. See the module docs.
pub struct Resampler {
    kernel: Arc<Kernel>,
    channels: usize,
    /// Input frames per output frame as `step / den`.
    step: u64,
    den: u64,
    /// The cutoff scale c = min(1, out/in): the table is read at `c * u` for a
    /// tap `u` input frames from the output's time.
    cut: f32,
    /// Equal rates: a copy.
    pass: bool,
    /// Half the taps: `ceil(HALF / c)`.
    half: usize,
    /// The last `2 * half` input frames, interleaved, a ring.
    ring: Vec<f32>,
    coef: Vec<f32>,
    /// Absolute index (`half` frames of silence precede the stream) of the next
    /// input frame to be stored.
    next_in: u64,
    /// The next output's position: `whole + num / den`, in the same indexes.
    whole: u64,
    num: u64,
    flushing: bool,
    /// Input frames read when the flush began.
    end: u64,
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

impl Resampler {
    /// A converter from `in_rate` to `out_rate` Hz, for `channels` interleaved
    /// channels (1 to [`MAX_CHANNELS`]). Rates are 1..=[`MAX_RATE`]; their
    /// ratio must be within 1:16..16:1 ([`Error::Ratio`]).
    pub fn new(
        kernel: &Arc<Kernel>,
        in_rate: u32,
        out_rate: u32,
        channels: usize,
    ) -> Result<Resampler, Error> {
        if in_rate == 0 || out_rate == 0 || in_rate > MAX_RATE || out_rate > MAX_RATE {
            return Err(Error::Rate);
        }
        let g = gcd(in_rate as u64, out_rate as u64);
        Self::build(kernel, in_rate as u64 / g, out_rate as u64 / g, channels)
    }

    /// A converter by ratio, input frames per output frame (44100/48000 is
    /// 0.91875): NaN or infinite is [`Error::NotFinite`]; zero, negative or
    /// outside 1:16..16:1 is [`Error::Ratio`]. The ratio is rounded to a
    /// multiple of 2^-24 and then exact.
    pub fn with_ratio(
        kernel: &Arc<Kernel>,
        ratio: f64,
        channels: usize,
    ) -> Result<Resampler, Error> {
        if !ratio.is_finite() {
            return Err(Error::NotFinite);
        }
        if ratio <= 0.0 || ratio > MAX_RATIO as f64 || ratio < 1.0 / MAX_RATIO as f64 {
            return Err(Error::Ratio);
        }
        let step = libm::round(ratio * FLOAT_DEN as f64) as u64;
        let g = gcd(step, FLOAT_DEN);
        Self::build(kernel, step / g, FLOAT_DEN / g, channels)
    }

    fn build(
        kernel: &Arc<Kernel>,
        step: u64,
        den: u64,
        channels: usize,
    ) -> Result<Resampler, Error> {
        if channels == 0 || channels > MAX_CHANNELS {
            return Err(Error::Channels);
        }
        let m = MAX_RATIO as u64;
        if step == 0 || step > m * den || den > m * step {
            return Err(Error::Ratio);
        }
        // c = den / step when the rate falls (step > den), else 1.
        let pass = step == den;
        let (cut, half) = if pass {
            (1.0, 0)
        } else if step > den {
            let c = den as f64 / step as f64;
            (c as f32, libm::ceil(HALF as f64 / c) as usize)
        } else {
            (1.0, HALF)
        };
        let mut r = Resampler {
            kernel: Arc::clone(kernel),
            channels,
            step,
            den,
            cut,
            pass,
            half,
            ring: vec![0.0; 2 * half * channels],
            coef: vec![0.0; 2 * half],
            next_in: 0,
            whole: 0,
            num: 0,
            flushing: false,
            end: 0,
        };
        r.reset();
        Ok(r)
    }

    /// Back to the start of a stream: silence before it, no output owed.
    pub fn reset(&mut self) {
        self.ring.fill(0.0);
        // Pretend `half` frames of silence were already stored.
        self.next_in = self.half as u64;
        self.whole = self.half as u64;
        self.num = 0;
        self.flushing = false;
    }

    /// Taps of the filter: the work per output frame is this many table
    /// lookups and this many multiply-adds a channel. 0 for equal rates.
    pub fn taps(&self) -> usize {
        2 * self.half
    }

    /// Channels, interleaved.
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// The most frames `input_frames` input frames (and a flush) can make.
    pub fn max_output(&self, input_frames: usize) -> usize {
        let n = (input_frames as u128 * self.den as u128).div_ceil(self.step as u128);
        n.saturating_add(1).min(usize::MAX as u128) as usize
    }

    fn ready(&self) -> bool {
        self.next_in > self.whole + self.half as u64
    }

    /// Make one output frame at the current position and advance it.
    fn emit(&mut self, out: &mut [f32]) {
        let n = 2 * self.half;
        let f = (self.num as f64 / self.den as f64) as f32;
        // Tap j is input frame `whole - half + 1 + j`, at distance
        // `j - half + 1 - f` from the output's time.
        let mut sum = 0.0f32;
        for j in 0..n {
            let u = (j as f32 - (self.half as f32 - 1.0) - f).abs();
            let c = self.kernel.at(u * self.cut);
            self.coef[j] = c;
            sum += c;
        }
        let g = if sum.abs() > 1e-6 { 1.0 / sum } else { 1.0 };
        let first = (self.whole - self.half as u64 + 1) % n as u64;
        for (ch, o) in out.iter_mut().enumerate().take(self.channels) {
            let mut slot = first as usize;
            let mut acc = 0.0f32;
            for c in &self.coef {
                acc += c * self.ring[slot * self.channels + ch];
                slot += 1;
                if slot == n {
                    slot = 0;
                }
            }
            *o = crate::flush_tiny(acc * g);
        }
        self.num += self.step;
        self.whole += self.num / self.den;
        self.num %= self.den;
    }

    fn push(&mut self, frame: &[f32]) {
        let slot = (self.next_in % (2 * self.half) as u64) as usize * self.channels;
        for (d, s) in self.ring[slot..slot + self.channels].iter_mut().zip(frame) {
            *d = crate::clean(*s);
        }
        self.next_in += 1;
    }

    /// Convert interleaved `input` into `output`, as much as fits. Returns
    /// the frames read and written; if `read` is short of `input` the output
    /// is full, and the rest goes in the next call. Empty buffers are fine.
    /// [`Error::Misaligned`] if either is not whole frames, and
    /// [`Error::Flushed`] after a flush. Samples are read as the crate docs say.
    pub fn process(&mut self, input: &[f32], output: &mut [f32]) -> Result<Progress, Error> {
        let ch = self.channels;
        if !input.len().is_multiple_of(ch) || !output.len().is_multiple_of(ch) {
            return Err(Error::Misaligned);
        }
        if self.flushing {
            return Err(Error::Flushed);
        }
        if self.pass {
            let n = input.len().min(output.len());
            for (o, s) in output[..n].iter_mut().zip(input) {
                *o = crate::clean(*s);
            }
            return Ok(Progress {
                read: n / ch,
                written: n / ch,
            });
        }
        let (mut read, mut written) = (0, 0);
        let (in_frames, out_frames) = (input.len() / ch, output.len() / ch);
        loop {
            while self.ready() {
                if written == out_frames {
                    return Ok(Progress { read, written });
                }
                self.emit(&mut output[written * ch..(written + 1) * ch]);
                written += 1;
            }
            if read == in_frames {
                return Ok(Progress { read, written });
            }
            self.push(&input[read * ch..(read + 1) * ch]);
            read += 1;
        }
    }

    /// Make the output frames the input's end still owes, reading silence
    /// after it: returns `(frames written, done)`. Call again with more room
    /// until `done`. After it `process` is [`Error::Flushed`] until `reset`.
    /// [`Error::Misaligned`] if `output` is not whole frames.
    pub fn flush(&mut self, output: &mut [f32]) -> Result<(usize, bool), Error> {
        let ch = self.channels;
        if !output.len().is_multiple_of(ch) {
            return Err(Error::Misaligned);
        }
        if self.pass {
            self.flushing = true;
            return Ok((0, true));
        }
        if !self.flushing {
            self.flushing = true;
            // The silence read from here on is not input.
            self.end = self.next_in - self.half as u64;
        }
        let total_in = self.end;
        let out_frames = output.len() / ch;
        let mut written = 0;
        let zero = [0.0f32; MAX_CHANNELS];
        loop {
            // The output's time is before the end of the input?
            if self.whole - self.half as u64 >= total_in {
                return Ok((written, true));
            }
            if self.ready() {
                if written == out_frames {
                    return Ok((written, false));
                }
                self.emit(&mut output[written * ch..(written + 1) * ch]);
                written += 1;
            } else {
                self.push(&zero[..ch]);
            }
        }
    }
}
