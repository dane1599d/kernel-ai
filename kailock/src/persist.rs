//! The byte form of what must survive a restart: whether the screen was
//! locked and how many tries have failed. 13 bytes: `KLK` and a version, a
//! flags byte, the count (u32, little endian), and a CRC-32 of the first nine.
//! The checksum is unkeyed: it catches corruption, not tampering or rollback,
//! since whoever can write the bytes can write a good checksum or put back an
//! older form. Where they are kept is the caller's to protect.

use alloc::vec::Vec;

const MAGIC: [u8; 3] = *b"KLK";
const VERSION: u8 = 1;
/// The length of the byte form.
pub const LEN: usize = 13;

/// What is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Saved {
    pub locked: bool,
    pub fails: u32,
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

pub fn encode(s: Saved) -> Vec<u8> {
    let mut out = Vec::with_capacity(LEN);
    out.extend_from_slice(&MAGIC);
    out.push(VERSION);
    out.push(u8::from(s.locked));
    out.extend_from_slice(&s.fails.to_le_bytes());
    let crc = crc32(&out);
    out.extend_from_slice(&crc.to_le_bytes());
    // 3 + 1 + 1 + 4 + 4
    debug_assert_eq!(out.len(), LEN);
    out
}

/// `None` unless `bytes` is exactly a current byte form with a good checksum.
pub fn decode(bytes: &[u8]) -> Option<Saved> {
    if bytes.len() != LEN || bytes[..3] != MAGIC || bytes[3] != VERSION || bytes[4] > 1 {
        return None;
    }
    let crc = u32::from_le_bytes(bytes[9..13].try_into().ok()?);
    if crc != crc32(&bytes[..9]) {
        return None;
    }
    Some(Saved {
        locked: bytes[4] == 1,
        fails: u32::from_le_bytes(bytes[5..9].try_into().ok()?),
    })
}
