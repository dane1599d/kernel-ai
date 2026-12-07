//! Base64, strictly: what a picture's comment is.

use alloc::vec::Vec;

fn value(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// RFC 4648's base64 as `input`, or `None`. Strict: the length is a multiple
/// of four, padding (`=`) only at the end and of the right amount, no byte
/// outside the alphabet (white space and the URL alphabet included), and no
/// stray bits in the last character. `None` as well when the bytes would be
/// more than `max_out`; the output is allocated only once the whole input is
/// known good, at the length it will have.
pub fn decode_base64(input: &[u8], max_out: usize) -> Option<Vec<u8>> {
    if !input.len().is_multiple_of(4) {
        return None;
    }
    let pad = match input {
        [.., b'=', b'='] => 2,
        [.., b'='] => 1,
        _ => 0,
    };
    let body = &input[..input.len() - pad];
    let mut last = 0;
    for &b in body {
        last = value(b)?;
    }
    let n = input.len() / 4 * 3 - pad;
    if n > max_out {
        return None;
    }
    // The bits that do not make a byte are zero.
    match pad {
        1 if last & 0b11 != 0 => return None,
        2 if last & 0b1111 != 0 => return None,
        _ => {}
    }
    let mut out = Vec::with_capacity(n);
    for q in body.chunks(4) {
        let mut v = 0u32;
        for &b in q {
            v = v << 6 | u32::from(value(b)?);
        }
        let bytes = v << (6 * (4 - q.len()));
        out.extend_from_slice(&bytes.to_be_bytes()[1..q.len()]);
    }
    debug_assert_eq!(out.len(), n);
    Some(out)
}
