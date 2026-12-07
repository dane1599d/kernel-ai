//! `BI_RLE8` and `BI_RLE4`: runs, literals, line ends, deltas.

use crate::Error;
use crate::dib::{Header, RLE4};
use crate::pixels::Palette;

struct Canvas<'a> {
    out: &'a mut [u8],
    pal: &'a Palette<'a>,
    w: usize,
    h: usize,
    top_down: bool,
}

impl Canvas<'_> {
    fn put(&mut self, x: usize, y: usize, index: u8) {
        let color = self.pal.color(usize::from(index));
        let row = if self.top_down { y } else { self.h - 1 - y };
        let at = (row * self.w + x) * 4;
        self.out[at..at + 4].copy_from_slice(&color);
    }
}

/// Writes the pixels the codes draw; the rest stay as they were (clear). The
/// data may stop on a code boundary without an end-of-bitmap code; a code cut
/// in half is `Truncated`.
pub(crate) fn decode(
    data: &[u8],
    hdr: &Header,
    pal: &Palette,
    out: &mut [u8],
) -> Result<(), Error> {
    let nibbles = hdr.comp == RLE4;
    let (w, h) = (hdr.width, hdr.height);
    let mut c = Canvas {
        out,
        pal,
        w,
        h,
        top_down: hdr.top_down,
    };
    let (mut x, mut y, mut i) = (0usize, 0usize, 0usize);
    while i < data.len() {
        let n = usize::from(data[i]);
        let v = *data.get(i + 1).ok_or(Error::Truncated)?;
        i += 2;
        if n > 0 {
            // A run: `n` pixels of `v` (RLE4: its two nibbles in turn).
            if y >= h {
                return Err(Error::Rle);
            }
            // A run past the row's end is clipped, as browsers do.
            for k in 0..n.min(w - x) {
                let index = match (nibbles, k % 2) {
                    (false, _) => v,
                    (true, 0) => v >> 4,
                    (true, _) => v & 15,
                };
                c.put(x + k, y, index);
            }
            x = (x + n).min(w);
            continue;
        }
        match v {
            0 => {
                // End of line.
                x = 0;
                y += 1;
                if y > h {
                    return Err(Error::Rle);
                }
            }
            1 => return Ok(()),
            2 => {
                let step = data.get(i..i + 2).ok_or(Error::Truncated)?;
                i += 2;
                x += usize::from(step[0]);
                y += usize::from(step[1]);
                if x > w || y > h {
                    return Err(Error::Rle);
                }
            }
            _ => {
                // A literal of `v` pixels, padded to a whole number of words.
                let count = usize::from(v);
                let bytes = if nibbles { count.div_ceil(2) } else { count };
                let lit = data.get(i..i + bytes).ok_or(Error::Truncated)?;
                if y >= h {
                    return Err(Error::Rle);
                }
                for k in 0..count.min(w - x) {
                    let b = lit[if nibbles { k / 2 } else { k }];
                    let index = match (nibbles, k % 2) {
                        (false, _) => b,
                        (true, 0) => b >> 4,
                        (true, _) => b & 15,
                    };
                    c.put(x + k, y, index);
                }
                x = (x + count).min(w);
                i = (i + bytes + (bytes & 1)).min(data.len());
            }
        }
    }
    Ok(())
}
