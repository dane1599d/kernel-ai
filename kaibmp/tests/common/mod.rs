//! Builders for small BMP and ICO files.
#![allow(dead_code)]

use kaibmp::Limits;

pub fn limits() -> Limits {
    Limits::DEFAULT
}

pub fn u16le(v: u16) -> [u8; 2] {
    v.to_le_bytes()
}

pub fn u32le(v: u32) -> [u8; 4] {
    v.to_le_bytes()
}

/// A 40-byte INFO header.
pub fn info(w: i32, h: i32, bpp: u16, comp: u32, used: u32) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend(u32le(40));
    v.extend(w.to_le_bytes());
    v.extend(h.to_le_bytes());
    v.extend(u16le(1));
    v.extend(u16le(bpp));
    v.extend(u32le(comp));
    v.extend([0; 4]);
    v.extend([0; 8]);
    v.extend(u32le(used));
    v.extend(u32le(0));
    v
}

/// A 12-byte CORE header.
pub fn core(w: u16, h: u16, bpp: u16) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend(u32le(12));
    v.extend(u16le(w));
    v.extend(u16le(h));
    v.extend(u16le(1));
    v.extend(u16le(bpp));
    v
}

/// A V4 (108) or V5 (124) header with masks.
pub fn v45(size: u32, w: i32, h: i32, bpp: u16, comp: u32, masks: [u32; 4]) -> Vec<u8> {
    let mut v = info(w, h, bpp, comp, 0);
    v[0..4].copy_from_slice(&u32le(size));
    for m in masks {
        v.extend(u32le(m));
    }
    v.resize(size as usize, 0);
    v
}

/// A BMP file: file header, then the parts, with the pixel offset after
/// `header` and `palette` (plus `gap` bytes).
pub fn bmp(header: &[u8], palette: &[u8], pixels: &[u8]) -> Vec<u8> {
    bmp_gap(header, palette, 0, pixels)
}

pub fn bmp_gap(header: &[u8], palette: &[u8], gap: usize, pixels: &[u8]) -> Vec<u8> {
    let offset = 14 + header.len() + palette.len() + gap;
    let mut v = b"BM".to_vec();
    v.extend(u32le((offset + pixels.len()) as u32));
    v.extend([0; 4]);
    v.extend(u32le(offset as u32));
    v.extend(header);
    v.extend(palette);
    v.extend(vec![0; gap]);
    v.extend(pixels);
    v
}

/// A palette of BGRX entries from RGB triples.
pub fn palette(colors: &[[u8; 3]]) -> Vec<u8> {
    colors.iter().flat_map(|c| [c[2], c[1], c[0], 0]).collect()
}

/// One icon directory entry's inputs.
pub struct Part<'a> {
    pub w: u8,
    pub h: u8,
    pub a: u16,
    pub b: u16,
    pub data: &'a [u8],
}

pub fn ico_file(kind: u16, parts: &[Part]) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend(u16le(0));
    v.extend(u16le(kind));
    v.extend(u16le(parts.len() as u16));
    let mut at = 6 + 16 * parts.len();
    for p in parts {
        v.extend([p.w, p.h, 0, 0]);
        v.extend(u16le(p.a));
        v.extend(u16le(p.b));
        v.extend(u32le(p.data.len() as u32));
        v.extend(u32le(at as u32));
        at += p.data.len();
    }
    for p in parts {
        v.extend(p.data);
    }
    v
}

/// An icon DIB: INFO header with doubled height, optional palette, colour
/// rows (bottom-up, already padded) and the mask rows.
pub fn icon_dib(w: i32, h: i32, bpp: u16, palette: &[u8], colour: &[u8], mask: &[u8]) -> Vec<u8> {
    let used = (palette.len() / 4) as u32;
    let mut v = info(w, h * 2, bpp, 0, used);
    v.extend(palette);
    v.extend(colour);
    v.extend(mask);
    v
}
