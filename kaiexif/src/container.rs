//! Finding the Exif block in a JPEG, PNG or WebP file.

use crate::{Ceiling, Error, Limits};
use core::ops::Range;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
const EXIF: &[u8] = b"Exif\0\0";

fn be32(b: &[u8], at: usize) -> Option<u32> {
    let b = b.get(at..at + 4)?;
    Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    let b = b.get(at..at + 4)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// The Exif block's range in `file`, from its TIFF header on; `None` if the
/// file has no Exif. A bare TIFF block (optionally after `Exif\0\0`) is itself.
pub fn find(file: &[u8], limits: &Limits) -> Result<Option<Range<usize>>, Error> {
    if file.len() > limits.max_input {
        return Err(Error::TooBig(Ceiling::Input));
    }
    let found = if file.starts_with(&[0xff, 0xd8]) {
        jpeg(file)?
    } else if file.starts_with(PNG) {
        png(file)?
    } else if file.len() >= 12 && &file[..4] == b"RIFF" && &file[8..12] == b"WEBP" {
        webp(file)?
    } else if file.starts_with(EXIF) || file.starts_with(b"II*\0") || file.starts_with(b"MM\0*") {
        Some(0..file.len())
    } else {
        return Err(Error::Unknown);
    };
    let Some(mut block) = found else {
        return Ok(None);
    };
    // PNG and WebP writers sometimes keep the JPEG's prefix.
    if file[block.clone()].starts_with(EXIF) {
        block.start += EXIF.len();
    }
    if block.len() > limits.max_block {
        return Err(Error::TooBig(Ceiling::Block));
    }
    Ok(Some(block))
}

/// Segments up to the scan: the first APP1 that starts `Exif\0\0`.
fn jpeg(file: &[u8]) -> Result<Option<Range<usize>>, Error> {
    let mut i = 2;
    loop {
        // A marker is 0xFF, any number of 0xFF fill bytes, then its code.
        if i >= file.len() {
            return Ok(None);
        }
        if file[i] != 0xff {
            return Err(Error::Container);
        }
        while i < file.len() && file[i] == 0xff {
            i += 1;
        }
        let Some(&marker) = file.get(i) else {
            return Ok(None);
        };
        i += 1;
        match marker {
            // End of image, start of scan: no more headers.
            0xd9 | 0xda => return Ok(None),
            // Markers with no length.
            0x00 | 0x01 | 0xd0..=0xd8 => {}
            _ => {
                let len = file.get(i..i + 2).ok_or(Error::Container)?;
                let len = usize::from(u16::from_be_bytes([len[0], len[1]]));
                if len < 2 || i + len > file.len() {
                    return Err(Error::Container);
                }
                let body = i + 2..i + len;
                if marker == 0xe1 && file[body.clone()].starts_with(EXIF) {
                    return Ok(Some(body));
                }
                i += len;
            }
        }
    }
}

/// Chunks: the `eXIf` chunk's data.
fn png(file: &[u8]) -> Result<Option<Range<usize>>, Error> {
    let mut i = PNG.len();
    while i + 8 <= file.len() {
        let len = u64::from(be32(file, i).ok_or(Error::Container)?);
        let kind = &file[i + 4..i + 8];
        let start = i + 8;
        let end = start as u64 + len;
        if end > file.len() as u64 {
            return Err(Error::Container);
        }
        let end = end as usize;
        match kind {
            b"eXIf" => return Ok(Some(start..end)),
            b"IEND" => return Ok(None),
            _ => {}
        }
        // The chunk's CRC follows its data.
        i = end + 4;
    }
    Ok(None)
}

/// RIFF chunks: the `EXIF` chunk's data.
fn webp(file: &[u8]) -> Result<Option<Range<usize>>, Error> {
    let declared = u64::from(le32(file, 4).ok_or(Error::Container)?) + 8;
    let limit = declared.min(file.len() as u64) as usize;
    let mut i = 12;
    while i + 8 <= limit {
        let len = u64::from(le32(file, i + 4).ok_or(Error::Container)?);
        let start = i + 8;
        let end = start as u64 + len;
        if end > limit as u64 {
            return Err(Error::Container);
        }
        let end = end as usize;
        if &file[i..i + 4] == b"EXIF" {
            return Ok(Some(start..end));
        }
        // Chunks are padded to an even size.
        i = end + (end - start) % 2;
    }
    Ok(None)
}
