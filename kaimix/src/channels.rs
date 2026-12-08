//! Mono to stereo and stereo to mono, interleaved f32.
//!
//! Mono to stereo copies the sample to both sides, at unity: a mono stream
//! sounds as loud on each speaker as it did on one. Stereo to mono averages
//! the two, `(l + r) / 2`, so it cannot pass full scale however the two
//! correlate (it is 3 dB lower than the sum most players use for centred
//! material, and never clips).

use crate::Error;

/// `input` (n mono frames) to `out` (2n samples). [`Error::Length`] unless
/// `out.len() == 2 * input.len()`.
pub fn mono_to_stereo(input: &[f32], out: &mut [f32]) -> Result<(), Error> {
    if input.len().checked_mul(2) != Some(out.len()) {
        return Err(Error::Length);
    }
    for (s, o) in input.iter().zip(out.as_chunks_mut::<2>().0) {
        o[0] = *s;
        o[1] = *s;
    }
    Ok(())
}

/// `input` (n stereo frames, 2n samples) to `out` (n samples).
/// [`Error::Misaligned`] for an odd `input`, [`Error::Length`] unless
/// `out.len() == input.len() / 2`. A sample that is NaN or infinite counts as
/// 0 in the average and one past [`crate::SAMPLE_LIMIT`] is held to it.
pub fn stereo_to_mono(input: &[f32], out: &mut [f32]) -> Result<(), Error> {
    if !input.len().is_multiple_of(2) {
        return Err(Error::Misaligned);
    }
    if input.len() / 2 != out.len() {
        return Err(Error::Length);
    }
    for (i, o) in input.as_chunks::<2>().0.iter().zip(out.iter_mut()) {
        *o = (crate::clean(i[0]) + crate::clean(i[1])) * 0.5;
    }
    Ok(())
}
