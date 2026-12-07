//! Block lacing (Matroska "Lacing"): several frames in one block. Every size
//! is checked against the payload as it is read, so a count or a size that
//! overflows is refused before anything is built from it.

use alloc::vec::Vec;

use crate::Error;
use crate::ebml::read_vint;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lacing {
    None,
    Xiph,
    FixedSize,
    Ebml,
}

impl Lacing {
    pub fn from_flags(flags: u8) -> Lacing {
        match (flags >> 1) & 3 {
            0 => Lacing::None,
            1 => Lacing::Xiph,
            2 => Lacing::FixedSize,
            _ => Lacing::Ebml,
        }
    }
}

/// The frames of a block's payload as `(offset, length)` pairs inside it.
/// `work` counts the bytes of lace header read.
pub(crate) fn split(
    kind: Lacing,
    p: &[u8],
    max_frames: usize,
    work: &mut u64,
) -> Result<Vec<(usize, usize)>, Error> {
    if kind == Lacing::None {
        return Ok(alloc::vec![(0, p.len())]);
    }
    let count = *p.first().ok_or(Error::BadLace)? as usize + 1;
    if count > max_frames {
        return Err(Error::TooMany);
    }
    let mut at = 1usize;
    let mut sizes: Vec<usize> = Vec::new();
    match kind {
        Lacing::Xiph => {
            for _ in 0..count - 1 {
                let mut size = 0usize;
                loop {
                    let b = *p.get(at).ok_or(Error::BadLace)?;
                    at += 1;
                    *work += 1;
                    size = size.checked_add(b as usize).ok_or(Error::BadLace)?;
                    if b != 255 {
                        break;
                    }
                }
                sizes.push(size);
            }
        }
        Lacing::Ebml => {
            let mut prev = 0i64;
            for i in 0..count - 1 {
                let (v, n, _) =
                    read_vint(p.get(at..).ok_or(Error::BadLace)?).map_err(|_| Error::BadLace)?;
                at += n;
                *work += n as u64;
                let size = if i == 0 {
                    i64::try_from(v).map_err(|_| Error::BadLace)?
                } else {
                    // A signed difference: the value less half the range.
                    let bias = (1i64 << (7 * n - 1)) - 1;
                    let delta = i64::try_from(v).map_err(|_| Error::BadLace)? - bias;
                    prev.checked_add(delta).ok_or(Error::BadLace)?
                };
                if size < 0 {
                    return Err(Error::BadLace);
                }
                prev = size;
                sizes.push(usize::try_from(size).map_err(|_| Error::BadLace)?);
            }
        }
        _ => {
            let rest = p.len() - 1;
            if !rest.is_multiple_of(count) {
                return Err(Error::BadLace);
            }
            *work += count as u64;
            let each = rest / count;
            // A frame of no bytes is no frame, and would let a few bytes of
            // header stand for up to 256 of them.
            if each == 0 {
                return Err(Error::BadLace);
            }
            return Ok((0..count).map(|i| (1 + i * each, each)).collect());
        }
    }
    // The sizes read, then the last frame takes what is left.
    let mut total = 0usize;
    for s in &sizes {
        total = total.checked_add(*s).ok_or(Error::BadLace)?;
    }
    let data = p.len() - at;
    if total > data {
        return Err(Error::BadLace);
    }
    sizes.push(data - total);
    *work += sizes.len() as u64;
    let mut out = Vec::with_capacity(sizes.len());
    let mut off = at;
    for s in sizes {
        out.push((off, s));
        off += s;
    }
    Ok(out)
}
