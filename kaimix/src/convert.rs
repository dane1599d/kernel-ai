//! i16, i24 and f32, with TPDF dither going down to 16 bits.
//!
//! f32 is -1.0..=1.0 with full scale at +-1.0: an i16 x is x / 32768, an i24 is
//! x / 8388608 (so the most negative value is exactly -1.0 and the most
//! positive is just under 1.0). An i24 is held in an `i32` (sign-extended;
//! [`i24_packed_to_f32`] reads the three-byte little-endian form WAV and HDA
//! use). Going up is exact.
//!
//! Going down rounds to the nearest and clamps to the format's range. The f32
//! input is read as the crate reads every sample (see the crate docs): NaN and
//! infinity are 0, not full scale, and a sample past `SAMPLE_LIMIT` is held
//! to it, which lands on the format's limit and is counted in `clipped`. To 16 bits the quantiser is dithered ([`Dither`]): triangular noise of
//! +-1 LSB, the sum of two uniform ones, added before the rounding. That makes
//! the error's mean and power independent of the signal (mean square 1/4 LSB^2:
//! 1/12 for the rounding, 1/6 for the dither) and keeps a signal under 1 LSB
//! in the output instead of rounding it to silence. The generator is a
//! xorshift64* from a seed you give, so the same input and seed always give
//! the same samples.

use crate::Error;

const I16_SCALE: f32 = 32768.0;
const I24_SCALE: f32 = 8_388_608.0;
/// i24's range.
pub const I24_MIN: i32 = -(1 << 23);
/// i24's range.
pub const I24_MAX: i32 = (1 << 23) - 1;

/// The dither generator: deterministic xorshift64*.
#[derive(Clone, Debug)]
pub struct Dither {
    state: u64,
}

impl Dither {
    /// From `seed`. A seed of 0 (which xorshift cannot use) is read as 1.
    pub fn new(seed: u64) -> Dither {
        Dither {
            state: if seed == 0 { 1 } else { seed },
        }
    }

    fn next_u32(&mut self) -> u32 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        (x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) as u32
    }

    /// Uniform in [-0.5, 0.5).
    fn uniform(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 * (1.0 / 16_777_216.0) - 0.5
    }

    /// One triangular-PDF value in (-1, 1) LSB: mean 0, variance 1/6.
    pub fn tpdf(&mut self) -> f32 {
        self.uniform() + self.uniform()
    }
}

fn check(len_in: usize, len_out: usize) -> Result<(), Error> {
    if len_in == len_out {
        Ok(())
    } else {
        Err(Error::Length)
    }
}

/// i16 to f32. [`Error::Length`] unless the slices are the same length.
pub fn i16_to_f32(input: &[i16], out: &mut [f32]) -> Result<(), Error> {
    check(input.len(), out.len())?;
    for (s, o) in input.iter().zip(out) {
        *o = *s as f32 / I16_SCALE;
    }
    Ok(())
}

/// i24 (in an `i32`) to f32. A value outside [`I24_MIN`]..=[`I24_MAX`] is
/// clamped to it. Returns how many were. [`Error::Length`] on unequal slices.
pub fn i24_to_f32(input: &[i32], out: &mut [f32]) -> Result<usize, Error> {
    check(input.len(), out.len())?;
    let mut clamped = 0;
    for (s, o) in input.iter().zip(out) {
        let v = (*s).clamp(I24_MIN, I24_MAX);
        clamped += (v != *s) as usize;
        *o = v as f32 / I24_SCALE;
    }
    Ok(clamped)
}

/// An `i32` holding a `bits`-bit sample (kaiaudio's `Audio::bits`: 8, 12, 16,
/// 20, 24, or any 1 to 32) to f32 at full scale 2^(bits-1). A value outside the
/// depth's range is clamped to it, and the number clamped is returned.
/// [`Error::Depth`] for 0 or more than 32 bits, [`Error::Length`] on unequal
/// slices. Above 24 bits an f32 cannot hold every sample; it rounds.
pub fn i32_to_f32(input: &[i32], bits: u8, out: &mut [f32]) -> Result<usize, Error> {
    if bits == 0 || bits > 32 {
        return Err(Error::Depth);
    }
    check(input.len(), out.len())?;
    let (lo, hi) = (-(1i64 << (bits - 1)), (1i64 << (bits - 1)) - 1);
    let scale = 1.0 / (1u64 << (bits - 1)) as f64;
    let mut clamped = 0;
    for (s, o) in input.iter().zip(out) {
        let v = i64::from(*s).clamp(lo, hi);
        clamped += usize::from(v != i64::from(*s));
        *o = (v as f64 * scale) as f32;
    }
    Ok(clamped)
}

/// Packed little-endian i24 (3 bytes a sample) to f32. [`Error::Misaligned`]
/// unless `bytes.len()` is a multiple of 3, [`Error::Length`] unless
/// `out.len() == bytes.len() / 3`.
pub fn i24_packed_to_f32(bytes: &[u8], out: &mut [f32]) -> Result<(), Error> {
    if !bytes.len().is_multiple_of(3) {
        return Err(Error::Misaligned);
    }
    check(bytes.len() / 3, out.len())?;
    for (b, o) in bytes.as_chunks::<3>().0.iter().zip(out) {
        // Sign-extend through the top byte.
        let v = i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8;
        *o = v as f32 / I24_SCALE;
    }
    Ok(())
}

/// What a conversion down did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Quantised {
    /// Samples past full scale, held at the format's limit.
    pub clipped: usize,
    /// Integer input samples outside the i24 range, clamped before going down
    /// (`i24_to_i16` only).
    pub clamped_input: usize,
}

fn round_clamp(v: f32, min: i32, max: i32, q: &mut Quantised) -> i32 {
    // The scaled sample is at most 1e6 x 2^23, which an i32 cannot hold: the
    // cast saturates, so it lands on the clamp.
    let r = libm::roundf(v);
    let i = (r.clamp(-2.0e9, 2.0e9)) as i32;
    if i < min || i > max {
        q.clipped += 1;
    }
    i.clamp(min, max)
}

/// f32 to i16, rounded, with TPDF dither from `dither` when given, clamped
/// to -32768..=32767 (counted in `clipped`). Samples are read as in the
/// module docs. [`Error::Length`] on unequal slices.
pub fn f32_to_i16(
    input: &[f32],
    out: &mut [i16],
    mut dither: Option<&mut Dither>,
) -> Result<Quantised, Error> {
    check(input.len(), out.len())?;
    let mut q = Quantised::default();
    for (s, o) in input.iter().zip(out) {
        let mut v = crate::clean(*s) * I16_SCALE;
        if let Some(d) = dither.as_deref_mut() {
            v += d.tpdf();
        }
        *o = round_clamp(v, i16::MIN as i32, i16::MAX as i32, &mut q) as i16;
    }
    Ok(q)
}

/// f32 to i24 in an `i32`, rounded and clamped to [`I24_MIN`]..=[`I24_MAX`],
/// without dither (24 bits is below any converter's noise). Samples are read as
/// in the module docs. [`Error::Length`] on unequal slices.
pub fn f32_to_i24(input: &[f32], out: &mut [i32]) -> Result<Quantised, Error> {
    check(input.len(), out.len())?;
    let mut q = Quantised::default();
    for (s, o) in input.iter().zip(out) {
        *o = round_clamp(crate::clean(*s) * I24_SCALE, I24_MIN, I24_MAX, &mut q);
    }
    Ok(q)
}

/// i24 (in an `i32`) down to i16 with the same dither as [`f32_to_i16`]. An
/// input outside the i24 range is clamped to it and counted in
/// `clamped_input`; a result past the i16 range is held and counted in
/// `clipped`. [`Error::Length`] on unequal slices.
pub fn i24_to_i16(
    input: &[i32],
    out: &mut [i16],
    mut dither: Option<&mut Dither>,
) -> Result<Quantised, Error> {
    check(input.len(), out.len())?;
    let mut q = Quantised::default();
    for (s, o) in input.iter().zip(out) {
        // 24 to 16 bits is a division by 256, in units of the 16-bit LSB.
        let c = (*s).clamp(I24_MIN, I24_MAX);
        q.clamped_input += usize::from(c != *s);
        let mut v = c as f32 / 256.0;
        if let Some(d) = dither.as_deref_mut() {
            v += d.tpdf();
        }
        *o = round_clamp(v, i16::MIN as i32, i16::MAX as i32, &mut q) as i16;
    }
    Ok(q)
}
