//! The DIB header, and the decode that drives the pixel readers.

use crate::pixels::{self, Chan, Palette};
use crate::{Ceiling, Error, Image, Limits, MAX_PIXELS, rle};
use alloc::vec::Vec;

pub(crate) const RGB: u32 = 0;
pub(crate) const RLE8: u32 = 1;
pub(crate) const RLE4: u32 = 2;
pub(crate) const BITFIELDS: u32 = 3;

pub(crate) fn le16(d: &[u8], at: usize) -> Result<u16, Error> {
    let b = d.get(at..at + 2).ok_or(Error::Truncated)?;
    Ok(u16::from_le_bytes([b[0], b[1]]))
}

pub(crate) fn le32(d: &[u8], at: usize) -> Result<u32, Error> {
    let b = d.get(at..at + 4).ok_or(Error::Truncated)?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// What the header says, checked against the ceilings.
pub(crate) struct Header {
    pub width: usize,
    /// The image's height: half an icon DIB's.
    pub height: usize,
    pub top_down: bool,
    pub bpp: usize,
    pub comp: u32,
    /// Red, green, blue, alpha.
    pub masks: [Chan; 4],
    pub palette_at: usize,
    pub palette_len: usize,
    pub entry: usize,
    /// The first byte after the header, masks and palette.
    pub data_at: usize,
}

/// A row of `w` pixels of `bits` each, padded to four bytes.
pub(crate) fn stride(w: usize, bits: usize) -> Result<usize, Error> {
    let row = w.checked_mul(bits).and_then(|b| b.checked_add(31));
    Ok(row.ok_or(Error::Stride)? / 32 * 4)
}

fn parse(dib: &[u8], pixel_at: Option<usize>, ico: bool, limits: &Limits) -> Result<Header, Error> {
    let size = le32(dib, 0)? as usize;
    if !matches!(size, 12 | 40 | 52 | 56 | 108 | 124) {
        return Err(Error::Header);
    }
    if dib.len() < size {
        return Err(Error::Truncated);
    }
    let (w, h, planes, bpp, comp, used, entry);
    if size == 12 {
        w = i64::from(le16(dib, 4)?);
        h = i64::from(le16(dib, 6)?);
        (planes, bpp, comp, used, entry) = (le16(dib, 8)?, le16(dib, 10)?, RGB, 0, 3);
    } else {
        w = i64::from(le32(dib, 4)? as i32);
        h = i64::from(le32(dib, 8)? as i32);
        (planes, bpp, comp, used, entry) = (
            le16(dib, 12)?,
            le16(dib, 14)?,
            le32(dib, 16)?,
            le32(dib, 32)?,
            4,
        );
    }
    if planes != 1 {
        return Err(Error::Header);
    }
    if w <= 0 || h == 0 {
        return Err(Error::Dimensions);
    }
    let raw = h.unsigned_abs();
    // An icon's DIB holds the colour rows and the mask rows.
    let height = if ico {
        if raw % 2 != 0 {
            return Err(Error::Dimensions);
        }
        raw / 2
    } else {
        raw
    };
    let width = w as u64;
    if width > u64::from(limits.max_side) || height > u64::from(limits.max_side) {
        return Err(Error::TooBig(Ceiling::Side));
    }
    if width * height > limits.max_pixels.min(MAX_PIXELS) {
        return Err(Error::TooBig(Ceiling::Pixels));
    }
    let bpp = usize::from(bpp);
    if h < 0 && matches!(comp, RLE8 | RLE4) {
        return Err(Error::Unsupported("top-down RLE"));
    }
    let known = match comp {
        RGB => match size {
            12 => matches!(bpp, 1 | 4 | 8 | 24),
            _ => matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32),
        },
        RLE8 => bpp == 8 && !ico,
        RLE4 => bpp == 4 && !ico,
        BITFIELDS => matches!(bpp, 16 | 32),
        _ => return Err(Error::Unsupported("compression")),
    };
    if !known {
        return Err(Error::Unsupported("bits per pixel or compression"));
    }
    // The masks: in the header from 52 bytes, else three words after it.
    let mut extra = 0;
    let mut raw_masks = match (comp, bpp) {
        (BITFIELDS, _) if size == 40 => {
            extra = 12;
            [le32(dib, 40)?, le32(dib, 44)?, le32(dib, 48)?, 0]
        }
        (BITFIELDS, _) => {
            let alpha = if size >= 56 { le32(dib, 52)? } else { 0 };
            [le32(dib, 40)?, le32(dib, 44)?, le32(dib, 48)?, alpha]
        }
        (_, 16) => [0x7c00, 0x03e0, 0x001f, 0],
        (_, 32) => [0x00ff_0000, 0xff00, 0xff, if ico { 0xff00_0000 } else { 0 }],
        _ => [0; 4],
    };
    if bpp < 16 {
        raw_masks = [0; 4];
    }
    let mut masks = [Chan::NONE; 4];
    let mut seen = 0u32;
    for (i, m) in raw_masks.iter().enumerate() {
        let fits = bpp == 32 || u64::from(*m) < 1 << bpp;
        let empty = *m == 0 && i < 3 && matches!(bpp, 16 | 32);
        let overlap = seen & m != 0;
        let chan = Chan::new(*m);
        if empty || overlap || !fits || chan.is_none() {
            return Err(Error::Bitfields);
        }
        masks[i] = chan.unwrap_or(Chan::NONE);
        seen |= m;
    }
    // A palette: the table for 8 bits and fewer; for more, only skipped. An
    // icon must say it right; a BMP's count is clamped (and ignored past 8
    // bits), as its pixel offset says where the pixels are.
    let most = if bpp <= 8 { 1usize << bpp } else { 256 };
    let mut palette_len = if used == 0 && bpp <= 8 {
        most
    } else {
        used as usize
    };
    if palette_len > most {
        if ico {
            return Err(Error::Palette);
        }
        palette_len = if bpp <= 8 { most } else { 0 };
    }
    if !ico && bpp > 8 {
        palette_len = 0;
    }
    let palette_at = size + extra;
    if let (false, Some(at)) = (ico, pixel_at) {
        // The table ends where the pixels begin, if that is sooner.
        palette_len = palette_len.min(at.saturating_sub(palette_at) / entry);
    }
    let data_at = palette_at + palette_len * entry;
    if data_at > dib.len() {
        return Err(Error::Truncated);
    }
    Ok(Header {
        width: w as usize,
        height: height as usize,
        top_down: h < 0,
        bpp,
        comp,
        masks,
        palette_at,
        palette_len: if bpp <= 8 { palette_len } else { 0 },
        entry,
        data_at,
    })
}

/// Decodes a DIB: a header, a palette and pixels. `pixel_at` is where the
/// pixels start when a file header said so (a BMP); an icon's follow the
/// palette.
pub(crate) fn decode(
    dib: &[u8],
    pixel_at: Option<usize>,
    ico: bool,
    limits: &Limits,
) -> Result<Image, Error> {
    let hdr = parse(dib, pixel_at, ico, limits)?;
    let at = pixel_at.unwrap_or(hdr.data_at);
    if at < hdr.data_at || at > dib.len() {
        return Err(Error::Offset);
    }
    let data = &dib[at..];
    let (w, h) = (hdr.width, hdr.height);
    let packed = hdr.comp == RLE8 || hdr.comp == RLE4;
    // What the file must hold, checked before the output is allocated.
    let colour = if packed {
        0
    } else {
        stride(w, hdr.bpp)?.checked_mul(h).ok_or(Error::Stride)?
    };
    let mask = if ico {
        stride(w, 1)?.checked_mul(h).ok_or(Error::Stride)?
    } else {
        0
    };
    let both = colour.checked_add(mask).ok_or(Error::Stride)?;
    // A 32-bit icon with an alpha channel may leave the mask out.
    let maskless = ico && hdr.bpp == 32 && hdr.masks[3].is_some() && data.len() >= colour;
    if data.len() < both && !maskless {
        return Err(Error::Truncated);
    }
    let bytes = w
        .checked_mul(h)
        .and_then(|p| p.checked_mul(4))
        .ok_or(Error::Stride)?;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(bytes).map_err(|_| Error::Memory)?;
    rgba.resize(bytes, 0);
    let table = &dib[hdr.palette_at..hdr.palette_at + hdr.palette_len * hdr.entry];
    let pal = Palette::new(table, hdr.entry);
    let mut alpha = false;
    if packed {
        rle::decode(data, &hdr, &pal, &mut rgba)?;
    } else {
        alpha = pixels::direct(data, &hdr, &pal, &mut rgba)?;
    }
    if ico && !(hdr.masks[3].is_some() && alpha) {
        let rows = data.get(colour..both).ok_or(Error::Truncated)?;
        pixels::and_mask(rows, &hdr, &mut rgba)?;
    } else if !ico && hdr.masks[3].is_some() && !alpha {
        // An alpha mask that is zero everywhere is a file that has none.
        for px in rgba.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
    }
    Ok(Image {
        width: w as u32,
        height: h as u32,
        rgba,
    })
}
