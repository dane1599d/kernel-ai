//! Chunk walking shared by RIFF (WAVE) and IFF (AIFF): an id, a size, a body,
//! and a pad byte after an odd body.
//!
//! Every chunk is bounds-checked against the form's own end, which the caller
//! has already checked against the file, so no size in the file can reach past
//! the bytes. An odd-sized body is followed by a pad byte; a writer that left
//! it off the last chunk is tolerated (nothing follows to be misread), one that
//! left it off a middle chunk is not detectable here and shows as the next
//! header being nonsense, which the checks on sizes then refuse.

use crate::Error;

pub(crate) struct Walk<'a> {
    bytes: &'a [u8],
    at: usize,
    end: usize,
    big: bool,
}

pub(crate) fn word(b: &[u8], at: usize, big: bool) -> u32 {
    let w = [b[at], b[at + 1], b[at + 2], b[at + 3]];
    if big {
        u32::from_be_bytes(w)
    } else {
        u32::from_le_bytes(w)
    }
}

pub(crate) fn half(b: &[u8], at: usize, big: bool) -> u16 {
    let w = [b[at], b[at + 1]];
    if big {
        u16::from_be_bytes(w)
    } else {
        u16::from_le_bytes(w)
    }
}

pub(crate) fn quad(b: &[u8], at: usize, big: bool) -> u64 {
    let mut w = [0u8; 8];
    w.copy_from_slice(&b[at..at + 8]);
    if big {
        u64::from_be_bytes(w)
    } else {
        u64::from_le_bytes(w)
    }
}

impl<'a> Walk<'a> {
    /// Chunks of `bytes[at..end]` (`end` within `bytes`), sizes big-endian if `big`.
    pub fn new(bytes: &'a [u8], at: usize, end: usize, big: bool) -> Self {
        Walk {
            bytes,
            at,
            end: end.min(bytes.len()),
            big,
        }
    }

    /// The next chunk's id and its declared 32-bit size, or `None` at the end.
    /// Call [`Walk::body`] next, with the size to use.
    pub fn header(&mut self) -> Result<Option<([u8; 4], u32)>, Error> {
        if self.at == self.end {
            return Ok(None);
        }
        if self.end - self.at < 8 {
            return Err(Error::Truncated);
        }
        let id = [
            self.bytes[self.at],
            self.bytes[self.at + 1],
            self.bytes[self.at + 2],
            self.bytes[self.at + 3],
        ];
        let size = word(self.bytes, self.at + 4, self.big);
        self.at += 8;
        Ok(Some((id, size)))
    }

    /// The body of the chunk whose header was just read, `size` bytes, and move
    /// past it and its pad. A body that runs past the form's end is
    /// [`Error::Truncated`].
    pub fn body(&mut self, size: u64) -> Result<&'a [u8], Error> {
        let start = self.at;
        let len = usize::try_from(size).map_err(|_| Error::Truncated)?;
        let end = start.checked_add(len).ok_or(Error::Truncated)?;
        if end > self.end {
            return Err(Error::Truncated);
        }
        self.at = if len & 1 == 1 && end < self.end {
            end + 1
        } else {
            end
        };
        Ok(&self.bytes[start..end])
    }
}

/// A text chunk's value: up to the first NUL, trailing spaces dropped, UTF-8 or
/// else lossily. Dropped (`None`) if longer than `max` bytes.
pub(crate) fn text(body: &[u8], max: usize) -> Option<String> {
    if body.len() > max {
        return None;
    }
    let body = &body[..body.iter().position(|b| *b == 0).unwrap_or(body.len())];
    let s = String::from_utf8_lossy(body);
    Some(s.trim_end().to_owned())
}
