//! Sample files, one per format, and a zip builder.
#![allow(dead_code)]

use kaisniff::{Limits, Verdict, sniff};

pub fn l() -> Limits {
    Limits::default()
}

/// The sniffed (or supplied) essence of `content` with no `Content-Type`.
pub fn unknown(content: &[u8]) -> String {
    sniff(content, None, false, &l()).essence()
}

/// With a `Content-Type`.
pub fn with(content: &[u8], ct: &str) -> String {
    sniff(content, Some(ct.as_bytes()), false, &l()).essence()
}

pub fn is_supplied(content: &[u8], ct: &str, nosniff: bool) -> bool {
    matches!(
        sniff(content, Some(ct.as_bytes()), nosniff, &l()),
        Verdict::Supplied(_)
    )
}

pub fn png() -> Vec<u8> {
    let mut v = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    v.extend([0, 0, 0, 13]);
    v.extend(b"IHDR");
    v.extend([0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]);
    v
}

pub fn jpeg() -> Vec<u8> {
    vec![0xff, 0xd8, 0xff, 0xe0, 0, 16, b'J', b'F', b'I', b'F', 0]
}

pub fn gif() -> Vec<u8> {
    let mut v = b"GIF89a".to_vec();
    v.extend([1, 0, 1, 0, 0, 0, 0]);
    v
}

pub fn webp() -> Vec<u8> {
    let mut v = b"RIFF".to_vec();
    v.extend(26u32.to_le_bytes());
    v.extend(b"WEBPVP8 ");
    v.extend([0; 12]);
    v
}

pub fn bmp() -> Vec<u8> {
    let mut v = b"BM".to_vec();
    v.extend([0; 12]);
    v
}

pub fn ico() -> Vec<u8> {
    vec![0, 0, 1, 0, 1, 0, 16, 16, 0, 0, 1, 0, 32, 0]
}

pub fn cur() -> Vec<u8> {
    vec![0, 0, 2, 0, 1, 0, 16, 16, 0, 0, 1, 0, 32, 0]
}

pub fn pdf() -> Vec<u8> {
    b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n1 0 obj\n".to_vec()
}

pub fn flac() -> Vec<u8> {
    let mut v = b"fLaC".to_vec();
    v.extend([0x80, 0, 0, 34]);
    v.extend([0; 34]);
    v
}

pub fn ogg() -> Vec<u8> {
    let mut v = b"OggS\0\x02".to_vec();
    v.extend([0; 20]);
    v
}

/// An EBML header with `doctype`.
pub fn ebml(doctype: &str) -> Vec<u8> {
    let mut body = Vec::new();
    for (id, val) in [
        (&[0x42u8, 0x86][..], &[1u8][..]),
        (&[0x42, 0xf7], &[1]),
        (&[0x42, 0xf2], &[4]),
        (&[0x42, 0xf3], &[8]),
    ] {
        body.extend(id);
        body.push(0x80 | val.len() as u8);
        body.extend(val);
    }
    body.extend([0x42, 0x82, 0x80 | doctype.len() as u8]);
    body.extend(doctype.as_bytes());
    body.extend([0x42, 0x87, 0x81, 4, 0x42, 0x85, 0x81, 2]);
    let mut v = vec![0x1a, 0x45, 0xdf, 0xa3, 0x80 | body.len() as u8];
    v.extend(body);
    // A Segment begins.
    v.extend([
        0x18, 0x53, 0x80, 0x67, 0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    ]);
    v
}

pub fn webm() -> Vec<u8> {
    ebml("webm")
}

pub fn mp4() -> Vec<u8> {
    let mut v = vec![0, 0, 0, 24];
    v.extend(b"ftypisom");
    v.extend([0, 0, 2, 0]);
    v.extend(b"mp41");
    v.extend([0, 0, 0, 8]);
    v.extend(b"free");
    v
}

pub fn wav() -> Vec<u8> {
    let mut v = b"RIFF".to_vec();
    v.extend(36u32.to_le_bytes());
    v.extend(b"WAVEfmt ");
    v.extend([0; 16]);
    v
}

pub fn aiff() -> Vec<u8> {
    let mut v = b"FORM".to_vec();
    v.extend(30u32.to_be_bytes());
    v.extend(b"AIFFCOMM");
    v.extend([0; 8]);
    v
}

pub fn avi() -> Vec<u8> {
    let mut v = b"RIFF".to_vec();
    v.extend(36u32.to_le_bytes());
    v.extend(b"AVI LIST");
    v.extend([0; 8]);
    v
}

pub fn midi() -> Vec<u8> {
    let mut v = b"MThd".to_vec();
    v.extend([0, 0, 0, 6, 0, 1, 0, 2, 1, 0xe0]);
    v
}

pub fn mp3_id3() -> Vec<u8> {
    let mut v = b"ID3\x03\0\0\0\0\0\x0a".to_vec();
    v.extend([0; 10]);
    v
}

/// Two MPEG-1 layer III frames, 128 kbit/s at 44.1 kHz (417 bytes each).
pub fn mp3_frames() -> Vec<u8> {
    let mut v = Vec::new();
    for _ in 0..2 {
        v.extend([0xff, 0xfb, 0x90, 0x00]);
        v.extend(vec![0u8; 413]);
    }
    v
}

pub fn gzip() -> Vec<u8> {
    vec![0x1f, 0x8b, 0x08, 0, 0, 0, 0, 0, 0, 3]
}

pub fn rar() -> Vec<u8> {
    let mut v = b"Rar!\x1a\x07\x00".to_vec();
    v.extend([0; 8]);
    v
}

/// One zip local file entry: stored, sizes in the header.
pub fn zip_entry(name: &str, data: &[u8]) -> Vec<u8> {
    let mut v = b"PK\x03\x04".to_vec();
    v.extend([20, 0, 0, 0, 0, 0, 0, 0, 0, 0]); // version, flags, method, time, date
    v.extend([0; 4]); // crc
    v.extend((data.len() as u32).to_le_bytes());
    v.extend((data.len() as u32).to_le_bytes());
    v.extend((name.len() as u16).to_le_bytes());
    v.extend([0, 0]);
    v.extend(name.as_bytes());
    v.extend(data);
    v
}

/// The same with the sizes left to a data descriptor.
pub fn zip_entry_streamed(name: &str, data: &[u8]) -> Vec<u8> {
    let mut v = zip_entry(name, data);
    v[6] = 8;
    v[18..26].fill(0);
    v
}

pub fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut v = Vec::new();
    for (n, d) in entries {
        v.extend(zip_entry(n, d));
    }
    v
}

pub fn odf(mime: &str) -> Vec<u8> {
    zip(&[
        ("mimetype", mime.as_bytes()),
        ("META-INF/manifest.xml", b"<m/>"),
    ])
}

pub fn ooxml(dir: &str) -> Vec<u8> {
    let part = format!("{dir}/document.xml");
    zip(&[
        ("[Content_Types].xml", b"<Types/>"),
        ("_rels/.rels", b"<Relationships/>"),
        (&part, b"<x/>"),
    ])
}

pub fn ttf() -> Vec<u8> {
    let mut v = vec![0, 1, 0, 0, 0, 12, 0, 0x80, 0, 3, 0, 0];
    v.extend([0; 8]);
    v
}

pub fn otf() -> Vec<u8> {
    let mut v = b"OTTO".to_vec();
    v.extend([0, 9, 0x01, 0, 0, 3, 0, 0]);
    v
}

pub fn woff() -> Vec<u8> {
    let mut v = b"wOFF".to_vec();
    v.extend([0, 1, 0, 0, 0, 0, 0, 0x40]);
    v
}

pub fn woff2() -> Vec<u8> {
    let mut v = b"wOF2".to_vec();
    v.extend([0, 1, 0, 0, 0, 0, 0, 0x40]);
    v
}

pub fn ttc() -> Vec<u8> {
    let mut v = b"ttcf".to_vec();
    v.extend([0, 1, 0, 0, 0, 0, 0, 2]);
    v
}

pub fn eot(version: [u8; 3]) -> Vec<u8> {
    let mut v = vec![0u8; 40];
    v[8..11].copy_from_slice(&version);
    v[34] = b'L';
    v[35] = b'P';
    v
}
