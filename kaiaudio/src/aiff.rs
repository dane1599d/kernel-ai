//! AIFF and AIFC: `FORM`, big-endian chunks, `COMM` with its 80-bit extended
//! sample rate, `SSND`, and the text chunks `NAME`, `AUTH`, `(c) ` and `ANNO` as
//! tags. AIFC's `NONE` (and `twos`) is big-endian PCM, `sowt` little-endian PCM
//! and `fl32`/`FL32` 32-bit float; any other compression is refused by name.
//!
//! PCM is bit-exact at the stream's own depth: AIFF stores a sample of 1 to 32
//! bits left-justified in whole bytes, and it is returned as the integer of
//! [`Audio::bits`] bits (a 12-bit sample in two bytes is shifted down 4).
//! 8-bit AIFF is signed. Float is returned as 32-bit integers like WAVE's.
//!
//! `COMM`'s frame count is the file's length: `SSND` must hold at least that
//! many frames ([`Error::Truncated`] if it is short), and bytes after them (the
//! block-aligning pad AIFF 1.3 allows) are ignored. A `COMM` of 0 frames needs
//! no `SSND`. The sample rate is rounded to the nearest whole Hz (22254.5454 is
//! 22255) and must then be 1 or more and within [`Limits::max_rate`]: zero,
//! negative, infinite, NaN, under half a Hz and huge values are each refused by
//! name, and the 80-bit value is converted by integer shifts so none of them
//! can overflow. Text chunks are UTF-8, else Mac Roman.

use crate::chunk::{MAC_ROMAN, Walk, half, text, word};
use crate::{Audio, Error, Format, Limits, keep_tag, make_room};

fn bad(why: &str) -> Error {
    Error::Bad(why.into())
}

/// The 80-bit IEEE extended value at `b[..10]` as a number of Hz, rounded.
fn extended(b: &[u8], limits: &Limits) -> Result<u32, Error> {
    let se = u16::from_be_bytes([b[0], b[1]]);
    let (neg, exp) = (se & 0x8000 != 0, i32::from(se & 0x7FFF));
    let mut m = [0u8; 8];
    m.copy_from_slice(&b[2..10]);
    let mant = u64::from_be_bytes(m);
    if exp == 0x7FFF {
        return Err(bad("the sample rate is infinite or not a number"));
    }
    if mant == 0 {
        return Err(bad("a sample rate of 0"));
    }
    if neg {
        return Err(bad("a negative sample rate"));
    }
    // value = mant * 2^(exp - 16383 - 63), the integer bit explicit.
    let shift = exp - 16383 - 63;
    let value = if shift >= 0 {
        // Left: the top set bit of mant lands at 63 + shift; past 32 is too big.
        if shift > 0 && (mant.leading_zeros() as i32) < shift || shift >= 64 {
            return Err(Error::TooBig("sample rate"));
        }
        mant << shift
    } else {
        let right = -shift;
        if right > 64 {
            return Err(bad("the sample rate is below 1 Hz"));
        }
        // To nearest: the bit just below the point adds one (right is 1..=64;
        // at 64 the whole part is 0, and mant >> right is under 2^63, so
        // nothing overflows). Half a Hz is 1 Hz, as it is when unnormalised.
        let whole = if right == 64 { 0 } else { mant >> right };
        whole + ((mant >> (right - 1)) & 1)
    };
    if value == 0 {
        return Err(bad("the sample rate is below 1 Hz"));
    }
    if value > u64::from(limits.max_rate) {
        return Err(Error::TooBig("sample rate"));
    }
    Ok(value as u32)
}

pub(crate) fn decode(bytes: &[u8], limits: &Limits) -> Result<Audio, Error> {
    if bytes.len() < 12 {
        return Err(Error::Truncated);
    }
    let aifc = match &bytes[8..12] {
        b"AIFF" => false,
        b"AIFC" => true,
        _ => return Err(Error::Unsupported),
    };
    let end = u64::from(word(bytes, 4, true)) + 8;
    if end > bytes.len() as u64 {
        return Err(Error::Truncated);
    }
    if end < 12 {
        return Err(bad("the form's size is smaller than its header"));
    }
    let (mut comm, mut ssnd) = (None, None);
    let mut tags = Vec::new();
    let mut w = Walk::new(bytes, 12, end as usize, true);
    while let Some((id, size)) = w.header()? {
        let body = w.body(u64::from(size))?;
        match &id {
            b"COMM" => {
                if comm.replace(body).is_some() {
                    return Err(bad("two COMM chunks"));
                }
            }
            b"SSND" => {
                if ssnd.replace(body).is_some() {
                    return Err(bad("two SSND chunks"));
                }
            }
            b"NAME" | b"AUTH" | b"(c) " | b"ANNO" if tags.len() < limits.max_tags => {
                if let Some(v) = text(body, limits.max_tag_bytes, Some(&MAC_ROMAN)) {
                    let key = match &id {
                        b"NAME" => "TITLE",
                        b"AUTH" => "ARTIST",
                        b"(c) " => "COPYRIGHT",
                        _ => "COMMENT",
                    };
                    keep_tag(&mut tags, key, &v, limits);
                }
            }
            _ => {}
        }
    }
    let comm = comm.ok_or_else(|| bad("no COMM chunk"))?;

    let need = if aifc { 22 } else { 18 };
    if comm.len() < need {
        return Err(bad("the COMM chunk is too short"));
    }
    let channels = half(comm, 0, true);
    let frames = u64::from(word(comm, 2, true));
    let size = half(comm, 6, true);
    let rate = extended(&comm[8..18], limits)?;
    let (mut little, mut float) = (false, false);
    if aifc {
        match &comm[18..22] {
            b"NONE" | b"twos" => {}
            b"sowt" => little = true,
            b"fl32" | b"FL32" => float = true,
            other => {
                return Err(Error::Bad(format!(
                    "unsupported: AIFC compression {:?}",
                    String::from_utf8_lossy(other)
                )));
            }
        }
    }
    if channels == 0 {
        return Err(bad("0 channels"));
    }
    if channels > limits.max_channels {
        return Err(Error::TooBig("channels"));
    }
    if !(1..=32).contains(&size) {
        return Err(bad("a sample size outside 1..=32 bits"));
    }
    if float && size != 32 {
        return Err(bad("an fl32 file whose sample size is not 32"));
    }
    let width = usize::from(size).div_ceil(8);
    // SSND: offset, block size, then `offset` bytes to skip. It is optional
    // when there are no frames to hold.
    let data = match ssnd {
        Some(ssnd) => {
            if ssnd.len() < 8 {
                return Err(bad("the SSND chunk is shorter than 8 bytes"));
            }
            let offset = word(ssnd, 0, true) as usize;
            ssnd[8..]
                .get(offset..)
                .ok_or_else(|| bad("the SSND offset is past its chunk"))?
        }
        None if frames == 0 => &[],
        None => return Err(bad("no SSND chunk")),
    };
    let frame = width * usize::from(channels);
    let total = frames
        .checked_mul(u64::from(channels))
        .ok_or(Error::TooBig("total samples"))?;
    if total > limits.max_samples {
        return Err(Error::TooBig("total samples"));
    }
    let want = frames * frame as u64;
    if (data.len() as u64) < want {
        return Err(Error::Truncated);
    }
    // Bytes past the frames COMM counts are the block-aligning pad.
    let data = &data[..want as usize];
    let mut samples = Vec::new();
    make_room(&mut samples, total as usize, limits)?;
    for s in data.chunks_exact(width) {
        let mut b = [0u8; 4];
        let v = if float {
            let f = f32::from_be_bytes([s[0], s[1], s[2], s[3]]);
            crate::float_to_i32(f64::from(f))
        } else {
            // Left-justify the sample in an i32, then shift down to its depth.
            if little {
                for (i, x) in s.iter().rev().enumerate() {
                    b[i] = *x;
                }
            } else {
                b[..width].copy_from_slice(s);
            }
            i32::from_be_bytes(b) >> (32 - u32::from(size))
        };
        samples.push(v);
    }
    Ok(Audio {
        format: Format::Aiff,
        channels,
        rate,
        bits: if float { 32 } else { size as u8 },
        samples,
        vendor: None,
        tags,
        channel_mask: None,
    })
}
