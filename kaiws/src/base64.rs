//! Base64 (RFC 4648 section 4), by hand: the key and the accept value.

use alloc::vec::Vec;

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Appends the padded encoding of `d` to `out`.
pub fn encode(d: &[u8], out: &mut Vec<u8>) {
    out.reserve(d.len().div_ceil(3) * 4);
    for c in d.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        let at = |s: u32| ALPHABET[((n >> s) & 63) as usize];
        out.push(at(18));
        out.push(at(12));
        out.push(if c.len() > 1 { at(6) } else { b'=' });
        out.push(if c.len() > 2 { at(0) } else { b'=' });
    }
}

fn value(c: u8) -> Option<u32> {
    Some(u32::from(match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    }))
}

/// The strict decoding of `s`: padded, no other characters, and zero bits in
/// the unused tail. `None` for anything else.
pub fn decode(s: &[u8]) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let last = s.len() / 4;
    for (i, q) in s.as_chunks::<4>().0.iter().enumerate() {
        let pad = q.iter().rev().take_while(|&&c| c == b'=').count();
        if pad > 2 || (pad > 0 && i + 1 != last) {
            return None;
        }
        let mut n = 0u32;
        for &c in &q[..4 - pad] {
            n = (n << 6) | value(c)?;
        }
        n <<= 6 * pad as u32;
        let b = n.to_be_bytes();
        if pad == 2 && b[2] != 0 || pad == 1 && b[3] != 0 {
            return None;
        }
        out.extend_from_slice(&b[1..4 - pad]);
    }
    Some(out)
}
