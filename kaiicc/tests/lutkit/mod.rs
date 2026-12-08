//! LUT tags for the tests: `mft1`, `mft2` and `mAB ` writers, and profiles
//! that have a LUT and no matrix tags.
#![allow(dead_code)]

use super::*;

pub fn be16(v: u16) -> [u8; 2] {
    v.to_be_bytes()
}

pub fn pad4(v: &mut Vec<u8>) {
    while !v.len().is_multiple_of(4) {
        v.push(0);
    }
}

/// `mft2`: `inputs` tables of `n`, a CLUT, 3 tables of `m`.
pub fn mft2(
    inputs: u8,
    grid: u8,
    in_tabs: &[Vec<u16>],
    clut: &[u16],
    out_tabs: &[Vec<u16>],
) -> Vec<u8> {
    let mut v = b"mft2\0\0\0\0".to_vec();
    v.extend([inputs, 3, grid, 0]);
    for k in [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0] {
        v.extend(s15(k).to_be_bytes());
    }
    v.extend(be16(in_tabs[0].len() as u16));
    v.extend(be16(out_tabs[0].len() as u16));
    for t in in_tabs {
        t.iter().for_each(|e| v.extend(be16(*e)));
    }
    clut.iter().for_each(|e| v.extend(be16(*e)));
    for t in out_tabs {
        t.iter().for_each(|e| v.extend(be16(*e)));
    }
    v
}

/// `mft1`: 256-entry byte tables.
pub fn mft1(
    inputs: u8,
    grid: u8,
    in_tabs: &[Vec<u8>],
    clut: &[u8],
    out_tabs: &[Vec<u8>],
) -> Vec<u8> {
    let mut v = b"mft1\0\0\0\0".to_vec();
    v.extend([inputs, 3, grid, 0]);
    for k in [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0] {
        v.extend(s15(k).to_be_bytes());
    }
    in_tabs.iter().for_each(|t| v.extend(t));
    v.extend(clut);
    out_tabs.iter().for_each(|t| v.extend(t));
    v
}

pub fn ramp16(n: usize) -> Vec<u16> {
    (0..n).map(|i| (i * 65535 / (n - 1)) as u16).collect()
}

pub fn ramp8() -> Vec<u8> {
    (0..=255).collect()
}

/// An mAB's elements, each already padded to four, in the order given, with
/// the offsets they get (0 for an absent one), and a way to override them.
#[derive(Clone, Default)]
pub struct Mab {
    pub inputs: u8,
    pub outputs: u8,
    pub b: Vec<u8>,
    pub matrix: Vec<u8>,
    pub m: Vec<u8>,
    pub clut: Vec<u8>,
    pub a: Vec<u8>,
    /// Replaces an offset: b, matrix, m, clut, a.
    pub over: [Option<u32>; 5],
}

pub fn curves(cs: &[Vec<u8>]) -> Vec<u8> {
    let mut v = Vec::new();
    for c in cs {
        v.extend(c);
        pad4(&mut v);
    }
    v
}

pub fn three(c: Vec<u8>) -> Vec<u8> {
    curves(&[c.clone(), c.clone(), c])
}

/// A matrix element: 9 and 3 s15Fixed16.
pub fn mab_matrix(m: [[f64; 3]; 3], o: [f64; 3]) -> Vec<u8> {
    let mut v = Vec::new();
    for r in m {
        r.iter().for_each(|k| v.extend(s15(*k).to_be_bytes()));
    }
    o.iter().for_each(|k| v.extend(s15(*k).to_be_bytes()));
    v
}

/// A CLUT element: 16 grid bytes, precision, 3 pad, data.
pub fn mab_clut(grid: &[u8], precision: u8, data: &[u16]) -> Vec<u8> {
    let mut v = grid.to_vec();
    v.resize(16, 0);
    v.push(precision);
    v.extend([0, 0, 0]);
    for e in data {
        if precision == 1 {
            v.push((*e >> 8) as u8);
        } else {
            v.extend(be16(*e));
        }
    }
    pad4(&mut v);
    v
}

impl Mab {
    pub fn bytes(&self) -> Vec<u8> {
        let mut v = b"mAB \0\0\0\0".to_vec();
        v.extend([self.inputs, self.outputs, 0, 0]);
        let parts = [&self.b, &self.matrix, &self.m, &self.clut, &self.a];
        let mut at = 32u32;
        let mut offs = [0u32; 5];
        for (i, p) in parts.iter().enumerate() {
            if !p.is_empty() {
                offs[i] = at;
                at += p.len() as u32;
            }
            if let Some(o) = self.over[i] {
                offs[i] = o;
            }
        }
        offs.iter().for_each(|o| v.extend(o.to_be_bytes()));
        parts.iter().for_each(|p| v.extend(p.iter()));
        v
    }
}

/// A profile of only a LUT tag (and a white point), RGB or gray.
pub fn lut_profile(
    tag: [u8; 4],
    data: Vec<u8>,
    space: [u8; 4],
    pcs: [u8; 4],
    major: u8,
) -> Vec<u8> {
    let h = Hdr {
        space,
        pcs,
        major,
        ..Hdr::default()
    };
    build(&h, &[(*b"wtpt", xyz(0.9642, 1.0, 0.8249)), (tag, data)])
}

pub fn rgb_lut(data: Vec<u8>, pcs: [u8; 4]) -> Vec<u8> {
    // A2B1, the colorimetric table: the tests that mean the perceptual one
    // (version 4 A2B0, with its black correction) say so.
    lut_profile(*b"A2B1", data, *b"RGB ", pcs, 4)
}

/// sRGB (D50-adapted) device value to XYZ, f64.
pub fn srgb_to_xyz(rgb: [f64; 3]) -> [f64; 3] {
    let l = rgb.map(srgb_dec);
    let c = SRGB;
    [0, 1, 2].map(|i| c[0][i] * l[0] + c[1][i] * l[1] + c[2][i] * l[2])
}

pub fn xyz_to_lab(xyz: [f64; 3]) -> [f64; 3] {
    let w = [0.9642, 1.0, 0.8249];
    let f = |t: f64| {
        if t > (6.0f64 / 29.0).powi(3) {
            t.cbrt()
        } else {
            t / (3.0 * (6.0f64 / 29.0).powi(2)) + 4.0 / 29.0
        }
    };
    let (fx, fy, fz) = (f(xyz[0] / w[0]), f(xyz[1] / w[1]), f(xyz[2] / w[2]));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// A CLUT of `grid` points a side, the first channel slowest, from `f`.
pub fn clut_of(grid: usize, f: &dyn Fn([f64; 3]) -> [u16; 3]) -> Vec<u16> {
    let mut v = Vec::with_capacity(grid * grid * grid * 3);
    let t = |i: usize| i as f64 / (grid - 1) as f64;
    for r in 0..grid {
        for g in 0..grid {
            for b in 0..grid {
                v.extend(f([t(r), t(g), t(b)]));
            }
        }
    }
    v
}
