//! Rows of pixels to RGBA8: palette, 16, 24 and 32 bits, and the AND mask.

use crate::Error;
use crate::dib::{Header, stride};

/// One colour channel's bit mask, and how to scale it to eight bits.
#[derive(Clone, Copy)]
pub(crate) struct Chan {
    mask: u32,
    shift: u32,
    max: u64,
}

impl Chan {
    pub(crate) const NONE: Chan = Chan {
        mask: 0,
        shift: 0,
        max: 0,
    };

    /// `None` if the bits are not one run of ones.
    pub(crate) fn new(mask: u32) -> Option<Chan> {
        if mask == 0 {
            return Some(Chan::NONE);
        }
        let shift = mask.trailing_zeros();
        let run = mask >> shift;
        (run & run.wrapping_add(1) == 0).then_some(Chan {
            mask,
            shift,
            max: u64::from(run),
        })
    }

    pub(crate) fn is_some(&self) -> bool {
        self.mask != 0
    }

    /// The channel of `v`, scaled to 0..=255 and rounded.
    fn get(&self, v: u32) -> u8 {
        let n = u64::from((v & self.mask) >> self.shift);
        if self.max == 255 {
            n as u8
        } else {
            ((n * 255 + self.max / 2) / self.max) as u8
        }
    }
}

/// A palette: `entry` bytes a colour, blue first.
pub(crate) struct Palette<'a> {
    table: &'a [u8],
    entry: usize,
}

impl<'a> Palette<'a> {
    pub(crate) fn new(table: &'a [u8], entry: usize) -> Palette<'a> {
        Palette { table, entry }
    }

    /// The colour at `index`; past the table it is black, as browsers paint it.
    pub(crate) fn color(&self, index: usize) -> [u8; 4] {
        match self.table.get(index * self.entry..index * self.entry + 3) {
            Some(c) => [c[2], c[1], c[0], 255],
            None => [0, 0, 0, 255],
        }
    }
}

/// Reads uncompressed rows into `out`. True if any pixel had a nonzero alpha
/// from an alpha mask.
pub(crate) fn direct(
    data: &[u8],
    h: &Header,
    pal: &Palette,
    out: &mut [u8],
) -> Result<bool, Error> {
    let (w, rows) = (h.width, h.height);
    let row_len = stride(w, h.bpp)?;
    let mut any = false;
    for (y, dst) in out.chunks_exact_mut(w * 4).enumerate() {
        let sy = if h.top_down { y } else { rows - 1 - y };
        let src = data
            .get(sy * row_len..(sy + 1) * row_len)
            .ok_or(Error::Truncated)?;
        match h.bpp {
            1 | 4 | 8 => {
                let per = 8 / h.bpp;
                let top = (1usize << h.bpp) - 1;
                for (x, px) in dst.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let byte = usize::from(src[x / per]);
                    let slot = per - 1 - x % per;
                    px.copy_from_slice(&pal.color((byte >> (slot * h.bpp)) & top));
                }
            }
            24 => {
                for (s, px) in src
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .zip(dst.as_chunks_mut::<4>().0.iter_mut())
                {
                    px.copy_from_slice(&[s[2], s[1], s[0], 255]);
                }
            }
            _ => {
                let size = h.bpp / 8;
                let [r, g, b, a] = &h.masks;
                for (s, px) in src
                    .chunks_exact(size)
                    .zip(dst.as_chunks_mut::<4>().0.iter_mut())
                {
                    let mut v = 0u32;
                    for (i, byte) in s.iter().enumerate() {
                        v |= u32::from(*byte) << (8 * i);
                    }
                    let alpha = if a.is_some() { a.get(v) } else { 255 };
                    any |= alpha != 0;
                    px.copy_from_slice(&[r.get(v), g.get(v), b.get(v), alpha]);
                }
            }
        }
    }
    Ok(any)
}

/// Sets each pixel's alpha from the 1-bit AND mask rows: 1 is transparent.
pub(crate) fn and_mask(mask: &[u8], h: &Header, out: &mut [u8]) -> Result<(), Error> {
    let (w, rows) = (h.width, h.height);
    let row_len = stride(w, 1)?;
    for (y, dst) in out.chunks_exact_mut(w * 4).enumerate() {
        let sy = if h.top_down { y } else { rows - 1 - y };
        let src = mask
            .get(sy * row_len..(sy + 1) * row_len)
            .ok_or(Error::Truncated)?;
        for (x, px) in dst.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            px[3] = if src[x / 8] >> (7 - x % 8) & 1 == 1 {
                0
            } else {
                255
            };
        }
    }
    Ok(())
}
