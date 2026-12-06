//! Shared helpers: hex, collecting a block's fields, and the RFC's examples.
#![allow(dead_code)]

use kaih2::{Decoder, Error, Indexing};

pub type Pair = (Vec<u8>, Vec<u8>);

pub fn hex(s: &str) -> Vec<u8> {
    let s: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    assert!(s.len().is_multiple_of(2));
    s.chunks(2)
        .map(|p| u8::from_str_radix(core::str::from_utf8(p).unwrap(), 16).unwrap())
        .collect()
}

/// All the fields of a block, owned.
pub fn fields(d: &mut Decoder, block: &[u8]) -> Result<Vec<Pair>, Error> {
    let mut v = Vec::new();
    d.decode(block, |f| v.push((f.name.to_vec(), f.value.to_vec())))?;
    Ok(v)
}

/// A dynamic table size update (RFC 7541 6.3): `001` and a 5-bit prefix.
pub fn size_update(n: usize) -> Vec<u8> {
    if n < 31 {
        return vec![0x20 | n as u8];
    }
    let mut out = vec![0x3F];
    let mut rest = n - 31;
    while rest >= 128 {
        out.push((rest % 128) as u8 | 0x80);
        rest /= 128;
    }
    out.push(rest as u8);
    out
}

pub fn pairs(list: &[(&str, &str)]) -> Vec<Pair> {
    list.iter()
        .map(|(n, v)| (n.as_bytes().to_vec(), v.as_bytes().to_vec()))
        .collect()
}

pub fn with(list: &[(&str, &str)], how: Indexing) -> Vec<(Vec<u8>, Vec<u8>, Indexing)> {
    list.iter()
        .map(|(n, v)| (n.as_bytes().to_vec(), v.as_bytes().to_vec(), how))
        .collect()
}

/// Encode a list with one `Indexing` onto `out`.
pub fn enc(e: &mut kaih2::Encoder, list: &[(&str, &str)], how: Indexing) -> Vec<u8> {
    let owned = with(list, how);
    let mut out = Vec::new();
    e.encode(owned.iter().map(|(n, v, h)| (&n[..], &v[..], *h)), &mut out);
    out
}
