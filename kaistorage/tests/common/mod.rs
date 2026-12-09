//! Helpers the test files share.

#![allow(dead_code)]

use kaistorage::{Area, Doc, Limits};
use std::sync::{Arc, LazyLock};

static URL: LazyLock<Arc<str>> = LazyLock::new(|| Arc::from("https://example.com/page"));

/// The URL every test write is tagged with. Made once, so a clone of it
/// allocates nothing.
pub fn url() -> Arc<str> {
    URL.clone()
}

/// `s` as UTF-16 code units.
pub fn u(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// The test partitions: a site and an origin, as the browser would key them.
pub type Key = (&'static str, &'static str);

pub const A: Key = ("example.com", "https://example.com");
pub const B: Key = ("example.org", "https://example.org");

pub const D1: Doc = Doc(1);
pub const D2: Doc = Doc(2);
pub const D3: Doc = Doc(3);

/// An area with `limits`, D1 and D2 attached to A, and D3 to B.
pub fn area_with(limits: Limits) -> Area<Key> {
    url();
    let mut area = Area::new(limits);
    area.attach(D1, A).unwrap();
    area.attach(D2, A).unwrap();
    area.attach(D3, B).unwrap();
    area
}

pub fn area() -> Area<Key> {
    area_with(Limits::default())
}

/// CRC-32 bit by bit, apart from the crate's table, to sign hand-made blobs.
pub fn crc32(bytes: &[u8]) -> u32 {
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

/// A blob from its parts, signed: `entries` are written as given, in the
/// order given, and `count` is what the header claims.
pub fn blob(version: u16, count: u32, entries: &[(&[u16], &[u16])]) -> Vec<u8> {
    let mut out = b"KSTO".to_vec();
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    for (k, v) in entries {
        for part in [k, v] {
            out.extend_from_slice(&(part.len() as u32).to_le_bytes());
            for unit in part.iter() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
        }
    }
    sign(out)
}

/// `body` with its CRC-32 appended.
pub fn sign(mut body: Vec<u8>) -> Vec<u8> {
    let crc = crc32(&body);
    body.extend_from_slice(&crc.to_le_bytes());
    body
}
