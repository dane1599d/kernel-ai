//! Pixels: a framebuffer with a stride, cropped, and written as a PNG.

use crate::{Error, Rect};
use kaimedia::encode::{EncodeError, EncodeLimits, Layout, encode_png};

/// An RGBA8 framebuffer. Rows are `stride` bytes apart; the last row need not
/// be padded out to the stride.
#[derive(Clone, Copy, Debug)]
pub struct Frame<'a> {
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    pub rgba: &'a [u8],
}

impl Frame<'_> {
    /// Checks the frame is what it says: not empty, the stride holds a row, the
    /// buffer holds every row. All sums are checked.
    fn check(&self) -> Result<(), Error> {
        if self.width == 0 || self.height == 0 {
            return Err(Error::Empty);
        }
        let row = (self.width as usize).checked_mul(4).ok_or(Error::Stride)?;
        if self.stride < row {
            return Err(Error::Stride);
        }
        let need = self
            .stride
            .checked_mul(self.height as usize - 1)
            .and_then(|n| n.checked_add(row))
            .ok_or(Error::Short)?;
        if self.rgba.len() < need {
            return Err(Error::Short);
        }
        Ok(())
    }
}

/// The pixels of `r` as tightly packed RGBA8, `r.w * r.h * 4` bytes. `r` must be
/// inside the frame. The buffer is made after every check.
pub fn crop(f: &Frame<'_>, r: Rect) -> Result<Vec<u8>, Error> {
    f.check()?;
    if r.w == 0 || r.h == 0 {
        return Err(Error::Empty);
    }
    let (x, y) = (
        u64::try_from(r.x).map_err(|_| Error::Outside)?,
        u64::try_from(r.y).map_err(|_| Error::Outside)?,
    );
    if x + u64::from(r.w) > u64::from(f.width) || y + u64::from(r.h) > u64::from(f.height) {
        return Err(Error::Outside);
    }
    let row = r.w as usize * 4;
    let mut out = Vec::with_capacity(row * r.h as usize);
    for line in 0..r.h as usize {
        // In the buffer: `check` proved the last row's end, this row is inside.
        let at = (y as usize + line) * f.stride + x as usize * 4;
        out.extend_from_slice(&f.rgba[at..at + row]);
    }
    Ok(out)
}

/// `r` of the frame as a PNG.
pub fn png(f: &Frame<'_>, r: Rect) -> Result<Vec<u8>, Error> {
    let px = crop(f, r)?;
    encode_png(r.w, r.h, Layout::Rgba8, &px, &EncodeLimits::default()).map_err(|e| match e {
        EncodeError::Empty => Error::Empty,
        EncodeError::TooBig(_) | EncodeError::Output(_) => Error::TooBig,
        _ => Error::Encode,
    })
}
