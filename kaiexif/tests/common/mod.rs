//! Builders for small Exif blocks and the files that carry them.
#![allow(dead_code)]

use kaiexif::Limits;

pub fn limits() -> Limits {
    Limits::DEFAULT
}

/// A value of one entry.
#[derive(Clone)]
pub enum V {
    Byte(Vec<u8>),
    Ascii(String),
    Short(Vec<u16>),
    Long(Vec<u32>),
    Rational(Vec<(u32, u32)>),
    /// Any type, count and bytes, as written.
    Raw(u16, u32, Vec<u8>),
}

pub fn e(tag: u16, v: V) -> (u16, V) {
    (tag, v)
}

pub fn ascii(s: &str) -> V {
    V::Ascii(s.to_string())
}

struct W {
    le: bool,
}

impl W {
    fn u16(&self, v: u16) -> [u8; 2] {
        if self.le {
            v.to_le_bytes()
        } else {
            v.to_be_bytes()
        }
    }
    fn u32(&self, v: u32) -> [u8; 4] {
        if self.le {
            v.to_le_bytes()
        } else {
            v.to_be_bytes()
        }
    }
}

/// An IFD at `base`: the table, then its out-of-line data; `next` after it.
fn ifd(w: &W, base: usize, entries: &[(u16, V)], next: u32) -> Vec<u8> {
    let table = 2 + 12 * entries.len() + 4;
    let mut head = w.u16(entries.len() as u16).to_vec();
    let mut data: Vec<u8> = Vec::new();
    for (tag, v) in entries {
        let (ty, count, mut bytes): (u16, u32, Vec<u8>) = match v {
            V::Byte(b) => (1, b.len() as u32, b.clone()),
            V::Ascii(s) => {
                let mut b = s.as_bytes().to_vec();
                b.push(0);
                (2, b.len() as u32, b)
            }
            V::Short(s) => (
                3,
                s.len() as u32,
                s.iter().flat_map(|x| w.u16(*x)).collect(),
            ),
            V::Long(s) => (
                4,
                s.len() as u32,
                s.iter().flat_map(|x| w.u32(*x)).collect(),
            ),
            V::Rational(s) => (
                5,
                s.len() as u32,
                s.iter()
                    .flat_map(|(n, d)| [w.u32(*n), w.u32(*d)].concat())
                    .collect(),
            ),
            V::Raw(ty, count, bytes) => (*ty, *count, bytes.clone()),
        };
        head.extend(w.u16(*tag));
        head.extend(w.u16(ty));
        head.extend(w.u32(count));
        if bytes.len() <= 4 {
            bytes.resize(4, 0);
            head.extend(bytes);
        } else {
            head.extend(w.u32((base + table + data.len()) as u32));
            data.extend(bytes);
            if data.len() % 2 == 1 {
                data.push(0);
            }
        }
    }
    head.extend(w.u32(next));
    head.extend(data);
    head
}

/// What goes in a block.
#[derive(Default, Clone)]
pub struct Parts {
    pub ifd0: Vec<(u16, V)>,
    pub exif: Vec<(u16, V)>,
    pub gps: Vec<(u16, V)>,
    /// The thumbnail's bytes; IFD1 is written for it.
    pub thumb: Option<Vec<u8>>,
}

/// A TIFF block: header, IFD0 (with pointers added), the Exif and GPS IFDs,
/// IFD1 and its thumbnail.
pub fn tiff(le: bool, p: &Parts) -> Vec<u8> {
    let w = W { le };
    let mut ifd0 = p.ifd0.clone();
    if !p.exif.is_empty() {
        ifd0.push((0x8769, V::Long(vec![0])));
    }
    if !p.gps.is_empty() {
        ifd0.push((0x8825, V::Long(vec![0])));
    }
    let sizes = |entries: &[(u16, V)]| ifd(&w, 0, entries, 0).len();
    let exif_at = 8 + sizes(&ifd0);
    let gps_at = exif_at + if p.exif.is_empty() { 0 } else { sizes(&p.exif) };
    let thumb_ifd_at = gps_at + if p.gps.is_empty() { 0 } else { sizes(&p.gps) };
    for (tag, v) in ifd0.iter_mut() {
        match *tag {
            0x8769 => *v = V::Long(vec![exif_at as u32]),
            0x8825 => *v = V::Long(vec![gps_at as u32]),
            _ => {}
        }
    }
    let ifd1: Vec<(u16, V)> = vec![(0x0201, V::Long(vec![0])), (0x0202, V::Long(vec![0]))];
    let thumb_at = thumb_ifd_at + sizes(&ifd1);
    let mut out = b"II".to_vec();
    if !le {
        out = b"MM".to_vec();
    }
    out.extend(w.u16(42));
    out.extend(w.u32(8));
    let next = if p.thumb.is_some() {
        thumb_ifd_at as u32
    } else {
        0
    };
    out.extend(ifd(&w, 8, &ifd0, next));
    if !p.exif.is_empty() {
        out.extend(ifd(&w, exif_at, &p.exif, 0));
    }
    if !p.gps.is_empty() {
        out.extend(ifd(&w, gps_at, &p.gps, 0));
    }
    if let Some(t) = &p.thumb {
        let ifd1 = vec![
            (0x0201, V::Long(vec![thumb_at as u32])),
            (0x0202, V::Long(vec![t.len() as u32])),
        ];
        out.extend(ifd(&w, thumb_ifd_at, &ifd1, 0));
        out.extend(t);
    }
    out
}

/// A TIFF block with a hand-written IFD0 at offset 8.
pub fn raw(le: bool, ifd0: &[u8]) -> Vec<u8> {
    let w = W { le };
    let mut out = if le { b"II".to_vec() } else { b"MM".to_vec() };
    out.extend(w.u16(42));
    out.extend(w.u32(8));
    out.extend(ifd0);
    out
}

pub fn jpeg(tiff: &[u8]) -> Vec<u8> {
    let mut v = vec![0xff, 0xd8, 0xff, 0xe0, 0, 16];
    v.extend(b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
    v.extend([0xff, 0xe1]);
    v.extend(((tiff.len() + 8) as u16).to_be_bytes());
    v.extend(b"Exif\0\0");
    v.extend(tiff);
    v.extend([
        0xff, 0xdb, 0, 4, 1, 2, 0xff, 0xda, 0, 2, 1, 2, 3, 0xff, 0xd9,
    ]);
    v
}

fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut v = (data.len() as u32).to_be_bytes().to_vec();
    v.extend(kind);
    v.extend(data);
    v.extend([0; 4]);
    v
}

pub fn png(tiff: &[u8]) -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    v.extend(png_chunk(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0]));
    v.extend(png_chunk(b"eXIf", tiff));
    v.extend(png_chunk(b"IDAT", &[1, 2, 3]));
    v.extend(png_chunk(b"IEND", &[]));
    v
}

pub fn webp(tiff: &[u8]) -> Vec<u8> {
    let mut body = b"WEBP".to_vec();
    body.extend(b"VP8X");
    body.extend(10u32.to_le_bytes());
    body.extend([0; 10]);
    body.extend(b"EXIF");
    body.extend((tiff.len() as u32).to_le_bytes());
    body.extend(tiff);
    if tiff.len() % 2 == 1 {
        body.push(0);
    }
    let mut v = b"RIFF".to_vec();
    v.extend((body.len() as u32).to_le_bytes());
    v.extend(body);
    v
}

/// Every container a block can arrive in, with a name.
pub fn wrapped(tiff: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("jpeg", jpeg(tiff)),
        ("png", png(tiff)),
        ("webp", webp(tiff)),
        ("bare", tiff.to_vec()),
    ]
}
