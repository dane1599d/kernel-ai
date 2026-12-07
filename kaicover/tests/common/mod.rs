//! Builders: pictures, FLAC files, Ogg streams, base64, Exif JPEGs.
#![allow(dead_code)]

pub use kaicover::*;

pub fn l() -> Limits {
    Limits::default()
}

fn tail(mut v: Vec<u8>, n: usize, salt: u8) -> Vec<u8> {
    v.extend((0..n).map(|i| (i % 251) as u8 ^ salt));
    v
}

/// Files that sniff as each image type, `n` bytes of tail (of `salt`) after
/// the magic.
pub fn png(n: usize) -> Vec<u8> {
    tail(b"\x89PNG\r\n\x1a\n".to_vec(), n, 1)
}
pub fn jpeg(n: usize) -> Vec<u8> {
    tail(vec![0xff, 0xd8, 0xff, 0xe0], n, 2)
}
pub fn gif(n: usize) -> Vec<u8> {
    tail(b"GIF89a".to_vec(), n, 3)
}
pub fn bmp(n: usize) -> Vec<u8> {
    tail(b"BM".to_vec(), n, 4)
}
pub fn webp(n: usize) -> Vec<u8> {
    tail(b"RIFF\x20\0\0\0WEBPVP8 ".to_vec(), n, 5)
}
pub fn html() -> Vec<u8> {
    b"<!DOCTYPE html><html><script>alert(1)</script></html>".to_vec()
}
pub fn svg() -> Vec<u8> {
    b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>".to_vec()
}

/// A PICTURE block's parts.
pub struct Pic<'a> {
    pub ty: u32,
    pub mime: &'a [u8],
    pub desc: &'a [u8],
    pub dims: [u32; 4],
    pub data: &'a [u8],
}

pub fn pic<'a>(ty: u32, mime: &'a str, data: &'a [u8]) -> Pic<'a> {
    Pic {
        ty,
        mime: mime.as_bytes(),
        desc: b"",
        dims: [0; 4],
        data,
    }
}

impl Pic<'_> {
    pub fn block(&self) -> Vec<u8> {
        raw_block(
            self.ty,
            self.mime.len() as u32,
            self.mime,
            self.desc.len() as u32,
            self.desc,
            self.dims,
            self.data.len() as u32,
            self.data,
        )
    }
}

/// A block with every length as given, true or not.
#[allow(clippy::too_many_arguments)]
pub fn raw_block(
    ty: u32,
    mime_len: u32,
    mime: &[u8],
    desc_len: u32,
    desc: &[u8],
    dims: [u32; 4],
    data_len: u32,
    data: &[u8],
) -> Vec<u8> {
    let mut v = ty.to_be_bytes().to_vec();
    v.extend(mime_len.to_be_bytes());
    v.extend(mime);
    v.extend(desc_len.to_be_bytes());
    v.extend(desc);
    for d in dims {
        v.extend(d.to_be_bytes());
    }
    v.extend(data_len.to_be_bytes());
    v.extend(data);
    v
}

/// A FLAC file of these blocks (type, body), the last flagged, and some audio.
pub fn flac(blocks: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let mut v = b"fLaC".to_vec();
    for (i, (ty, body)) in blocks.iter().enumerate() {
        let last = if i + 1 == blocks.len() { 0x80 } else { 0 };
        v.push(last | ty);
        v.extend(&(body.len() as u32).to_be_bytes()[1..]);
        v.extend(body);
    }
    v.extend([0xff, 0xf8, 0x69, 0x18, 0, 0, 0, 0]);
    v
}

pub fn streaminfo() -> (u8, Vec<u8>) {
    (0, vec![0; 34])
}

pub fn b64(data: &[u8]) -> Vec<u8> {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    for c in data.chunks(3) {
        let v = c.iter().fold(0u32, |a, b| a << 8 | u32::from(*b)) << (8 * (3 - c.len()));
        for i in 0..=c.len() {
            out.push(A[(v >> (18 - 6 * i) & 63) as usize]);
        }
        out.extend(std::iter::repeat_n(b'=', 3 - c.len()));
    }
    out
}

/// A `METADATA_BLOCK_PICTURE` comment.
pub fn mbp(block: &[u8]) -> Vec<u8> {
    let mut v = b"METADATA_BLOCK_PICTURE=".to_vec();
    v.extend(b64(block));
    v
}

/// A comment header: `prefix`, vendor, comments (and Vorbis's framing bit).
pub fn comment_packet(prefix: &[u8], comments: &[Vec<u8>]) -> Vec<u8> {
    let mut v = prefix.to_vec();
    v.extend(6u32.to_le_bytes());
    v.extend(b"kaitst");
    v.extend((comments.len() as u32).to_le_bytes());
    for c in comments {
        v.extend((c.len() as u32).to_le_bytes());
        v.extend(c);
    }
    if prefix.starts_with(b"\x03") {
        v.push(1);
    }
    v
}

pub fn vorbis_comments(c: &[Vec<u8>]) -> Vec<u8> {
    comment_packet(b"\x03vorbis", c)
}

pub fn opus_comments(c: &[Vec<u8>]) -> Vec<u8> {
    comment_packet(b"OpusTags", c)
}

/// Ogg's CRC, bit by bit.
pub fn crc(data: &[u8]) -> u32 {
    let mut c = 0u32;
    for &b in data {
        c ^= u32::from(b) << 24;
        for _ in 0..8 {
            c = if c & 0x8000_0000 != 0 {
                c << 1 ^ 0x04c1_1db7
            } else {
                c << 1
            };
        }
    }
    c
}

/// One page, its CRC right.
pub fn page(flags: u8, serial: u32, seq: u32, lacing: &[u8], body: &[u8]) -> Vec<u8> {
    let mut v = b"OggS\0".to_vec();
    v.push(flags);
    v.extend(0u64.to_le_bytes());
    v.extend(serial.to_le_bytes());
    v.extend(seq.to_le_bytes());
    v.extend([0; 4]);
    v.push(lacing.len() as u8);
    v.extend(lacing);
    v.extend(body);
    fix_crc(&mut v);
    v
}

/// Makes the CRC of the page at the start of `p` right.
pub fn fix_crc(p: &mut [u8]) {
    p[22..26].fill(0);
    let c = crc(&p[..page_len(p)]);
    p[22..26].copy_from_slice(&c.to_le_bytes());
}

pub fn page_len(p: &[u8]) -> usize {
    let n = usize::from(p[26]);
    27 + n + p[27..27 + n].iter().map(|&s| usize::from(s)).sum::<usize>()
}

/// Where each page of `file` begins.
pub fn page_starts(file: &[u8]) -> Vec<usize> {
    let (mut at, mut v) = (0, vec![]);
    while at < file.len() {
        v.push(at);
        at += page_len(&file[at..]);
    }
    v
}

/// An Ogg stream of these packets: every packet in 255-byte segments (a last
/// short one, a 0 when it fills), at most `segs` segments to a page, so that a
/// long packet runs over pages with the continuation flag set.
pub fn ogg(serial: u32, packets: &[Vec<u8>], segs: usize) -> Vec<u8> {
    let mut all: Vec<&[u8]> = vec![];
    for p in packets {
        all.extend(p.chunks(255));
        if p.len() % 255 == 0 {
            all.push(&[]);
        }
    }
    let (mut out, mut open) = (vec![], false);
    for (seq, group) in all.chunks(segs).enumerate() {
        let mut flags = if open { 1 } else { 0 };
        if seq == 0 {
            flags |= 2;
        }
        let lacing: Vec<u8> = group.iter().map(|s| s.len() as u8).collect();
        let body = group.concat();
        out.extend(page(flags, serial, seq as u32, &lacing, &body));
        open = group.last().is_some_and(|s| s.len() == 255);
    }
    out
}

pub fn vorbis_id() -> Vec<u8> {
    let mut v = b"\x01vorbis".to_vec();
    v.extend([0; 23]);
    v
}

pub fn opus_id() -> Vec<u8> {
    let mut v = b"OpusHead".to_vec();
    v.extend([1, 2, 0, 0, 0x80, 0xbb, 0, 0, 0, 0, 0]);
    v
}

pub fn setup() -> Vec<u8> {
    let mut v = b"\x05vorbis".to_vec();
    v.extend([7; 300]);
    v
}

pub fn vorbis_file(comments: &[Vec<u8>], segs: usize) -> Vec<u8> {
    ogg(7, &[vorbis_id(), vorbis_comments(comments), setup()], segs)
}

pub fn opus_file(comments: &[Vec<u8>], segs: usize) -> Vec<u8> {
    ogg(9, &[opus_id(), opus_comments(comments)], segs)
}

/// A TIFF block (little-endian) whose IFD1 gives a thumbnail at `at` of `len`
/// bytes, and the bytes at 56.
pub fn tiff(at: u32, len: u32, thumb: &[u8]) -> Vec<u8> {
    let mut v = b"II*\0".to_vec();
    v.extend(8u32.to_le_bytes());
    // IFD0: one entry (Orientation = 1), next IFD at 26.
    v.extend(1u16.to_le_bytes());
    for x in [0x0112u16, 3] {
        v.extend(x.to_le_bytes());
    }
    v.extend(1u32.to_le_bytes());
    v.extend([1, 0, 0, 0]);
    v.extend(26u32.to_le_bytes());
    // IFD1.
    v.extend(2u16.to_le_bytes());
    for (tag, val) in [(0x0201u16, at), (0x0202, len)] {
        v.extend(tag.to_le_bytes());
        v.extend(4u16.to_le_bytes());
        v.extend(1u32.to_le_bytes());
        v.extend(val.to_le_bytes());
    }
    v.extend(0u32.to_le_bytes());
    assert_eq!(v.len(), 56);
    v.extend(thumb);
    v
}

/// A JPEG with that block as its Exif.
pub fn jpeg_with(tiff: &[u8]) -> Vec<u8> {
    let mut v = vec![0xff, 0xd8, 0xff, 0xe1];
    v.extend(((tiff.len() + 8) as u16).to_be_bytes());
    v.extend(b"Exif\0\0");
    v.extend(tiff);
    v.extend([0xff, 0xdb, 0, 4, 1, 2, 0xff, 0xd9]);
    v
}

/// A JPEG whose Exif holds `thumb`.
pub fn photo(thumb: &[u8]) -> Vec<u8> {
    jpeg_with(&tiff(56, thumb.len() as u32, thumb))
}

/// The first picture's bytes of a read.
pub fn first(c: &Covers, file: &[u8]) -> Vec<u8> {
    c.pictures[0].bytes(file).unwrap().to_vec()
}
