//! The wire form of a frame (RFC 6455 section 5.2): the header, and writing a
//! whole frame. The rules about what may follow what are the [`Session`]'s.
//!
//! [`Session`]: crate::Session

use alloc::vec::Vec;

/// Opcodes.
pub const CONTINUATION: u8 = 0x0;
pub const TEXT: u8 = 0x1;
pub const BINARY: u8 = 0x2;
pub const CLOSE: u8 = 0x8;
pub const PING: u8 = 0x9;
pub const PONG: u8 = 0xA;

/// The most octets of a header: 2, 8 of length, 4 of mask.
pub const MAX_HEADER: usize = 14;

/// A length that RFC 6455 section 5.2 does not allow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadLength {
    /// A 64-bit length with the most significant bit set.
    TopBit,
    /// A 16-bit length under 126, or a 64-bit one under 65536: not the
    /// shortest form.
    NotShortest,
}

/// A parsed header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub fin: bool,
    /// RSV1..RSV3 as bits 2..0 (RSV1 is 0b100).
    pub rsv: u8,
    pub opcode: u8,
    pub mask: Option<[u8; 4]>,
    pub len: u64,
}

/// Parses the header at the start of `b`: `Ok(None)` when more octets are
/// needed, else the header and its size.
pub fn parse(b: &[u8]) -> Result<Option<(Header, usize)>, BadLength> {
    if b.len() < 2 {
        return Ok(None);
    }
    let masked = b[1] & 0x80 != 0;
    let l7 = b[1] & 0x7f;
    let ext = match l7 {
        126 => 2,
        127 => 8,
        _ => 0,
    };
    let total = 2 + ext + if masked { 4 } else { 0 };
    if b.len() < total {
        return Ok(None);
    }
    let len = match l7 {
        126 => {
            let v = u64::from(u16::from_be_bytes([b[2], b[3]]));
            if v < 126 {
                return Err(BadLength::NotShortest);
            }
            v
        }
        127 => {
            let mut a = [0u8; 8];
            a.copy_from_slice(&b[2..10]);
            let v = u64::from_be_bytes(a);
            if v >> 63 != 0 {
                return Err(BadLength::TopBit);
            }
            if v < 65_536 {
                return Err(BadLength::NotShortest);
            }
            v
        }
        n => u64::from(n),
    };
    let mask = masked.then(|| [b[total - 4], b[total - 3], b[total - 2], b[total - 1]]);
    let h = Header {
        fin: b[0] & 0x80 != 0,
        rsv: (b[0] >> 4) & 7,
        opcode: b[0] & 0x0f,
        mask,
        len,
    };
    Ok(Some((h, total)))
}

/// Applies `mask` to `data` in place, `pos` octets into the payload.
pub fn apply_mask(data: &mut [u8], mask: [u8; 4], pos: usize) {
    for (i, b) in data.iter_mut().enumerate() {
        *b ^= mask[(pos + i) & 3];
    }
}

/// Appends one frame (no reserved bits) with the shortest length form, masked
/// when `mask` is given.
pub fn write(out: &mut Vec<u8>, fin: bool, opcode: u8, payload: &[u8], mask: Option<[u8; 4]>) {
    write_rsv(out, fin, 0, opcode, payload, mask);
}

/// [`write`] with the reserved bits `rsv` (RSV1 is 0b100) set.
pub fn write_rsv(
    out: &mut Vec<u8>,
    fin: bool,
    rsv: u8,
    opcode: u8,
    payload: &[u8],
    mask: Option<[u8; 4]>,
) {
    out.push(u8::from(fin) << 7 | (rsv & 7) << 4 | (opcode & 0x0f));
    let m = if mask.is_some() { 0x80 } else { 0 };
    let n = payload.len();
    if n < 126 {
        out.push(m | n as u8);
    } else if n < 65_536 {
        out.push(m | 126);
        out.extend_from_slice(&(n as u16).to_be_bytes());
    } else {
        out.push(m | 127);
        out.extend_from_slice(&(n as u64).to_be_bytes());
    }
    match mask {
        None => out.extend_from_slice(payload),
        Some(k) => {
            out.extend_from_slice(&k);
            let at = out.len();
            out.extend_from_slice(payload);
            apply_mask(&mut out[at..], k, 0);
        }
    }
}
