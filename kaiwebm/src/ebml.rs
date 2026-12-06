//! EBML's variable-length numbers and the element walker (RFC 8794). Every
//! read is bounded by the parent's range; nothing here allocates.

use crate::Error;

/// An element id: one to four bytes, the length marker kept.
pub(crate) fn read_id(b: &[u8]) -> Result<(u32, usize), Error> {
    let first = *b.first().ok_or(Error::Truncated)?;
    let len = first.leading_zeros() as usize + 1;
    if len > 4 {
        return Err(Error::BadId);
    }
    let bytes = b.get(..len).ok_or(Error::Truncated)?;
    Ok((bytes.iter().fold(0u32, |v, &x| v << 8 | x as u32), len))
}

/// A variable-length integer with its marker removed: the value, its length
/// in bytes, and whether every value bit is 1 (an unknown size).
pub(crate) fn read_vint(b: &[u8]) -> Result<(u64, usize, bool), Error> {
    let first = *b.first().ok_or(Error::Truncated)?;
    let len = first.leading_zeros() as usize + 1;
    if len > 8 {
        return Err(Error::BadSize);
    }
    let bytes = b.get(..len).ok_or(Error::Truncated)?;
    let head = (first as u64) & ((1u64 << (8 - len)) - 1);
    let v = bytes[1..].iter().fold(head, |v, &x| v << 8 | x as u64);
    Ok((v, len, v == (1u64 << (7 * len)) - 1))
}

/// One element's place in the buffer.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Elem {
    pub id: u32,
    /// Where its header starts.
    pub start: usize,
    /// Where its body starts and ends.
    pub body: usize,
    pub end: usize,
    /// Its size was the reserved unknown size; `end` is then its parent's.
    pub unknown: bool,
}

impl Elem {
    /// Refuse an unknown size: only Segment and Cluster may have one.
    pub fn known(self) -> Result<Self, Error> {
        if self.unknown {
            Err(Error::UnknownSize)
        } else {
            Ok(self)
        }
    }
    pub fn bytes<'a>(&self, data: &'a [u8]) -> &'a [u8] {
        &data[self.body..self.end]
    }
}

/// Walks the children in `pos..end`, one header at a time.
pub(crate) struct Reader<'a> {
    pub data: &'a [u8],
    pub pos: usize,
    pub end: usize,
    /// Headers read: the work done, for the tests that bound it.
    pub work: u64,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8], pos: usize, end: usize) -> Self {
        Reader {
            data,
            pos,
            end,
            work: 0,
        }
    }

    /// The next child, with its size checked against what is left of the
    /// parent. An unknown size gives an element that runs to the parent's end.
    pub fn next(&mut self) -> Result<Option<Elem>, Error> {
        if self.pos >= self.end {
            return Ok(None);
        }
        self.work += 1;
        let rest = &self.data[self.pos..self.end];
        let (id, n) = read_id(rest)?;
        let (size, m, unknown) = read_vint(&rest[n..])?;
        let body = self.pos + n + m;
        let end = if unknown {
            self.end
        } else if size > (self.end - body) as u64 {
            return Err(Error::PastEnd);
        } else {
            body + size as usize
        };
        let e = Elem {
            id,
            start: self.pos,
            body,
            end,
            unknown,
        };
        self.pos = end;
        Ok(Some(e))
    }
}

/// An unsigned integer of 0 to 8 bytes.
pub(crate) fn uint(b: &[u8]) -> Result<u64, Error> {
    if b.len() > 8 {
        return Err(Error::BadValue);
    }
    Ok(b.iter().fold(0u64, |v, &x| v << 8 | x as u64))
}

/// A signed integer of 0 to 8 bytes.
pub(crate) fn sint(b: &[u8]) -> Result<i64, Error> {
    let u = uint(b)?;
    if b.is_empty() {
        return Ok(0);
    }
    let shift = 64 - 8 * b.len() as u32;
    Ok(((u << shift) as i64) >> shift)
}

/// A float of 0, 4 or 8 bytes; not a NaN or an infinity.
pub(crate) fn float(b: &[u8]) -> Result<f64, Error> {
    let f = match b.len() {
        0 => 0.0,
        4 => f32::from_be_bytes([b[0], b[1], b[2], b[3]]) as f64,
        8 => f64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]),
        _ => return Err(Error::BadValue),
    };
    if f.is_finite() {
        Ok(f)
    } else {
        Err(Error::BadValue)
    }
}

/// Without the zero bytes a tag editor may pad a string with (RFC 8794 13).
fn trim_nul(b: &[u8]) -> &[u8] {
    &b[..b.iter().rposition(|c| *c != 0).map_or(0, |i| i + 1)]
}

/// A Language: as `ascii`, but an empty one is the default, `eng`.
pub(crate) fn language(b: &[u8]) -> Result<&str, Error> {
    if trim_nul(b).is_empty() {
        Ok("eng")
    } else {
        ascii(b)
    }
}

/// Printable ASCII, not empty, not long: a codec id or a doctype. Trailing
/// zero bytes are padding and are dropped.
pub(crate) fn ascii(b: &[u8]) -> Result<&str, Error> {
    let b = trim_nul(b);
    if b.is_empty() || b.len() > 64 || !b.iter().all(|c| (0x20..=0x7E).contains(c)) {
        return Err(Error::BadValue);
    }
    core::str::from_utf8(b).map_err(|_| Error::BadValue)
}

/// Element ids this crate reads.
pub(crate) mod id {
    pub const EBML: u32 = 0x1A45DFA3;
    pub const DOC_TYPE: u32 = 0x4282;
    pub const SEGMENT: u32 = 0x18538067;
    pub const INFO: u32 = 0x1549A966;
    pub const TIMECODE_SCALE: u32 = 0x2AD7B1;
    pub const DURATION: u32 = 0x4489;
    pub const TRACKS: u32 = 0x1654AE6B;
    pub const TRACK_ENTRY: u32 = 0xAE;
    pub const TRACK_NUMBER: u32 = 0xD7;
    pub const TRACK_UID: u32 = 0x73C5;
    pub const TRACK_TYPE: u32 = 0x83;
    pub const CODEC_ID: u32 = 0x86;
    pub const CODEC_PRIVATE: u32 = 0x63A2;
    pub const CODEC_DELAY: u32 = 0x56AA;
    pub const SEEK_PRE_ROLL: u32 = 0x56BB;
    pub const DEFAULT_DURATION: u32 = 0x23E383;
    pub const LANGUAGE: u32 = 0x22B59C;
    pub const CONTENT_ENCODINGS: u32 = 0x6D80;
    pub const VIDEO: u32 = 0xE0;
    pub const PIXEL_WIDTH: u32 = 0xB0;
    pub const PIXEL_HEIGHT: u32 = 0xBA;
    pub const DISPLAY_WIDTH: u32 = 0x54B0;
    pub const DISPLAY_HEIGHT: u32 = 0x54BA;
    pub const AUDIO: u32 = 0xE1;
    pub const SAMPLING_FREQUENCY: u32 = 0xB5;
    pub const CHANNELS: u32 = 0x9F;
    pub const BIT_DEPTH: u32 = 0x6264;
    pub const CLUSTER: u32 = 0x1F43B675;
    pub const TIMECODE: u32 = 0xE7;
    pub const POSITION: u32 = 0xA7;
    pub const PREV_SIZE: u32 = 0xAB;
    pub const SIMPLE_BLOCK: u32 = 0xA3;
    pub const BLOCK_GROUP: u32 = 0xA0;
    pub const BLOCK: u32 = 0xA1;
    pub const BLOCK_DURATION: u32 = 0x9B;
    pub const REFERENCE_BLOCK: u32 = 0xFB;
    pub const SILENT_TRACKS: u32 = 0x5854;
    pub const ENCRYPTED_BLOCK: u32 = 0xAF;
    pub const VOID: u32 = 0xEC;
    pub const CRC32: u32 = 0xBF;
    pub const CUES: u32 = 0x1C53BB6B;
    pub const CUE_POINT: u32 = 0xBB;
    pub const CUE_TIME: u32 = 0xB3;
    pub const CUE_TRACK_POSITIONS: u32 = 0xB7;
    pub const CUE_TRACK: u32 = 0xF7;
    pub const CUE_CLUSTER_POSITION: u32 = 0xF1;

    /// What may sit directly inside a Cluster. An element with an unknown
    /// size ends at the first element that is not one of these.
    pub fn in_cluster(id: u32) -> bool {
        matches!(
            id,
            TIMECODE
                | POSITION
                | PREV_SIZE
                | SIMPLE_BLOCK
                | BLOCK_GROUP
                | SILENT_TRACKS
                | ENCRYPTED_BLOCK
                | VOID
                | CRC32
        )
    }
}
