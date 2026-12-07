//! `.ico` and `.cur`: the directory, the closest size, and each entry.

use crate::dib::{self, le16, le32};
use crate::{Ceiling, Error, Image, Limits};
use alloc::vec::Vec;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

/// One directory entry, as the directory says it (the image's own header is
/// what `decode` goes by).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub width: u32,
    pub height: u32,
    /// Bits per pixel; 0 in a cursor, whose field is the hotspot.
    pub bpp: u16,
    /// A cursor's hotspot (x, y).
    pub hotspot: Option<(u16, u16)>,
    /// The entry's size and place in the file.
    pub size: u32,
    pub offset: u32,
}

/// What an entry holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Frame<'a> {
    /// A DIB, decoded.
    Pixels(Image),
    /// A PNG file, as it is in the icon: for the PNG decoder.
    Png(&'a [u8]),
}

/// A parsed directory over the file's bytes.
pub struct Icon<'a> {
    data: &'a [u8],
    entries: Vec<Entry>,
    cursor: bool,
    limits: Limits,
}

impl<'a> Icon<'a> {
    /// Reads the directory and checks every entry lies in the file past it.
    pub fn parse(data: &'a [u8], limits: &Limits) -> Result<Icon<'a>, Error> {
        if data.len() > limits.max_input {
            return Err(Error::TooBig(Ceiling::Input));
        }
        if data.len() < 6 || le16(data, 0)? != 0 {
            return Err(Error::NotIcon);
        }
        let cursor = match le16(data, 2)? {
            1 => false,
            2 => true,
            _ => return Err(Error::NotIcon),
        };
        let count = usize::from(le16(data, 4)?);
        if count == 0 {
            return Err(Error::Empty);
        }
        if count > limits.max_entries {
            return Err(Error::TooBig(Ceiling::Entries));
        }
        let end = 6 + 16 * count;
        if data.len() < end {
            return Err(Error::Truncated);
        }
        let mut entries = Vec::new();
        entries
            .try_reserve_exact(count)
            .map_err(|_| Error::Memory)?;
        for k in 0..count {
            let at = 6 + 16 * k;
            // A side of 0 is 256.
            let side = |b: u8| if b == 0 { 256 } else { u32::from(b) };
            let (a, b) = (le16(data, at + 4)?, le16(data, at + 6)?);
            let (size, offset) = (le32(data, at + 8)?, le32(data, at + 12)?);
            let last = u64::from(offset) + u64::from(size);
            if size == 0 || (offset as usize) < end || last > data.len() as u64 {
                return Err(Error::Directory);
            }
            entries.push(Entry {
                width: side(data[at]),
                height: side(data[at + 1]),
                bpp: if cursor { 0 } else { b },
                hotspot: cursor.then_some((a, b)),
                size,
                offset,
            });
        }
        Ok(Icon {
            data,
            entries,
            cursor,
            limits: *limits,
        })
    }

    pub fn is_cursor(&self) -> bool {
        self.cursor
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The entry whose larger side is closest to `want`; on a tie the larger,
    /// then the one with more bits, then the first.
    pub fn best(&self, want: u32) -> Option<usize> {
        let key = |e: &Entry| {
            let side = e.width.max(e.height);
            (side.abs_diff(want), side < want, u16::MAX - e.bpp)
        };
        let mut best: Option<(usize, (u32, bool, u16))> = None;
        for (i, e) in self.entries.iter().enumerate() {
            let k = key(e);
            if best.is_none_or(|(_, b)| k < b) {
                best = Some((i, k));
            }
        }
        best.map(|(i, _)| i)
    }

    /// Decodes entry `index`.
    pub fn decode(&self, index: usize) -> Result<Frame<'a>, Error> {
        let e = self.entries.get(index).ok_or(Error::NoEntry)?;
        let (from, len) = (e.offset as usize, e.size as usize);
        let body = &self.data[from..from + len];
        if body.starts_with(PNG) {
            return Ok(Frame::Png(body));
        }
        dib::decode(body, None, true, &self.limits).map(Frame::Pixels)
    }
}
