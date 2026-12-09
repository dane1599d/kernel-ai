//! Archives built byte by byte: ustar, GNU and pax headers, the end blocks,
//! and gzip around them, with every field settable so a test can damage one.
#![allow(dead_code)]

pub const BLOCK: usize = 512;

/// A header block of `kind`, `name` and `size`: ustar's magic, or GNU's.
pub fn header(name: &[u8], kind: u8, size: u64, gnu: bool) -> [u8; BLOCK] {
    let mut b = [0u8; BLOCK];
    b[..name.len()].copy_from_slice(name);
    put(&mut b, 100, b"0000644\0");
    put(&mut b, 108, b"0001750\0");
    put(&mut b, 116, b"0001750\0");
    put(&mut b, 124, format!("{size:011o}\0").as_bytes());
    put(&mut b, 136, b"14540000000\0");
    b[156] = kind;
    if gnu {
        put(&mut b, 257, b"ustar  \0");
    } else {
        put(&mut b, 257, b"ustar\x0000");
    }
    checksum(&mut b);
    b
}

/// Writes `bytes` at `at`.
pub fn put(b: &mut [u8; BLOCK], at: usize, bytes: &[u8]) {
    b[at..at + bytes.len()].copy_from_slice(bytes);
}

/// Writes `bytes` at `at`, then the checksum again.
pub fn set(b: &mut [u8; BLOCK], at: usize, bytes: &[u8]) {
    put(b, at, bytes);
    checksum(b);
}

/// The header's checksum, written as tar writes it: six octal digits, NUL,
/// space.
pub fn checksum(b: &mut [u8; BLOCK]) {
    b[148..156].fill(b' ');
    let sum: u32 = b.iter().map(|&x| u32::from(x)).sum();
    put(b, 148, format!("{sum:06o}\0 ").as_bytes());
}

/// `header` followed by `data`, padded to a block.
pub fn with_data(header: [u8; BLOCK], data: &[u8]) -> Vec<u8> {
    let mut out = header.to_vec();
    out.extend_from_slice(data);
    out.resize(out.len().div_ceil(BLOCK) * BLOCK, 0);
    out
}

/// A ustar file.
pub fn file(name: &str, data: &[u8]) -> Vec<u8> {
    with_data(
        header(name.as_bytes(), b'0', data.len() as u64, false),
        data,
    )
}

/// A ustar folder.
pub fn folder(name: &str) -> Vec<u8> {
    header(name.as_bytes(), b'5', 0, false).to_vec()
}

/// An entry of any `kind` with no data.
pub fn of_kind(name: &str, kind: u8) -> Vec<u8> {
    header(name.as_bytes(), kind, 0, false).to_vec()
}

/// One pax record, its length counting itself.
pub fn record(key: &str, value: &str) -> String {
    let body = format!(" {key}={value}\n");
    let mut len = body.len() + 1;
    while format!("{len}").len() + body.len() != len {
        len += 1;
    }
    format!("{len}{body}")
}

/// A pax extended header (`x`, or `g` for global) of `records`.
pub fn pax(kind: u8, records: &[(&str, &str)]) -> Vec<u8> {
    let data: String = records.iter().map(|(k, v)| record(k, v)).collect();
    with_data(
        header(b"PaxHeaders/x", kind, data.len() as u64, false),
        data.as_bytes(),
    )
}

/// A GNU long name (`L`) or long link name (`K`), NUL-terminated.
pub fn gnu_long(kind: u8, name: &str) -> Vec<u8> {
    let mut data = name.as_bytes().to_vec();
    data.push(0);
    with_data(
        header(b"././@LongLink", kind, data.len() as u64, true),
        &data,
    )
}

/// A GNU file.
pub fn gnu_file(name: &str, data: &[u8]) -> Vec<u8> {
    with_data(header(name.as_bytes(), b'0', data.len() as u64, true), data)
}

/// `parts` and the two zero blocks that end an archive.
pub fn tar(parts: &[Vec<u8>]) -> Vec<u8> {
    let mut out: Vec<u8> = parts.concat();
    out.extend_from_slice(&[0; 2 * BLOCK]);
    out
}

/// `bytes` as one gzip member, with `flags`' optional fields (FNAME 0x08,
/// FCOMMENT 0x10, FEXTRA 0x04, FHCRC 0x02).
pub fn gzip_with(bytes: &[u8], flags: u8) -> Vec<u8> {
    let mut out = vec![0x1F, 0x8B, 8, flags, 0, 0, 0, 0, 0, 3];
    if flags & 0x04 != 0 {
        out.extend_from_slice(&[3, 0, b'a', b'b', b'c']);
    }
    if flags & 0x08 != 0 {
        out.extend_from_slice(b"archive.tar\0");
    }
    if flags & 0x10 != 0 {
        out.extend_from_slice(b"a comment\0");
    }
    if flags & 0x02 != 0 {
        let crc = crc32fast::hash(&out) as u16;
        out.extend_from_slice(&crc.to_le_bytes());
    }
    out.extend_from_slice(&miniz_oxide::deflate::compress_to_vec(bytes, 6));
    out.extend_from_slice(&crc32fast::hash(bytes).to_le_bytes());
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out
}

pub fn gzip(bytes: &[u8]) -> Vec<u8> {
    gzip_with(bytes, 0)
}

/// Opens and extracts `bytes`.
pub fn open(bytes: &[u8]) -> Result<kaitar::Tree, kaitar::Error> {
    open_with(bytes, kaitar::Limits::default())
}

pub fn open_with(bytes: &[u8], limits: kaitar::Limits) -> Result<kaitar::Tree, kaitar::Error> {
    let archive = kaitar::Archive::open(bytes, limits)?;
    let mut tree = kaitar::Tree::default();
    archive.extract(&mut tree)?;
    Ok(tree)
}
