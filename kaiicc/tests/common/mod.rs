//! Builders for profiles, and a reference sRGB pipeline in plain `f64` that
//! uses `std`'s `powf`, so the tests do not lean on the crate's own maths.
#![allow(dead_code)]

use kaiicc::Limits;

pub fn limits() -> Limits {
    Limits::default()
}

pub fn s15(v: f64) -> i32 {
    (v * 65536.0).round() as i32
}

pub fn xyz(x: f64, y: f64, z: f64) -> Vec<u8> {
    let mut v = b"XYZ \0\0\0\0".to_vec();
    for p in [x, y, z] {
        v.extend(s15(p).to_be_bytes());
    }
    v
}

pub fn sf32(vals: &[f64]) -> Vec<u8> {
    let mut v = b"sf32\0\0\0\0".to_vec();
    for p in vals {
        v.extend(s15(*p).to_be_bytes());
    }
    v
}

pub fn curv_identity() -> Vec<u8> {
    let mut v = b"curv\0\0\0\0".to_vec();
    v.extend(0u32.to_be_bytes());
    v
}

/// The gamma in u8Fixed8, as a `curv` of one entry.
pub fn curv_gamma(g: f64) -> Vec<u8> {
    let mut v = b"curv\0\0\0\0".to_vec();
    v.extend(1u32.to_be_bytes());
    v.extend(((g * 256.0).round() as u16).to_be_bytes());
    v
}

pub fn curv_table(t: &[u16]) -> Vec<u8> {
    let mut v = b"curv\0\0\0\0".to_vec();
    v.extend((t.len() as u32).to_be_bytes());
    for e in t {
        v.extend(e.to_be_bytes());
    }
    v
}

/// A `curv` that says it has `count` entries and carries `have`.
pub fn curv_lying(count: u32, have: usize) -> Vec<u8> {
    let mut v = b"curv\0\0\0\0".to_vec();
    v.extend(count.to_be_bytes());
    v.extend(vec![0u8; have * 2]);
    v
}

pub fn para_raw(func: u16, raw: &[i32]) -> Vec<u8> {
    let mut v = b"para\0\0\0\0".to_vec();
    v.extend(func.to_be_bytes());
    v.extend([0, 0]);
    for r in raw {
        v.extend(r.to_be_bytes());
    }
    v
}

pub fn para(func: u16, p: &[f64]) -> Vec<u8> {
    para_raw(func, &p.iter().map(|v| s15(*v)).collect::<Vec<_>>())
}

pub fn srgb_trc() -> Vec<u8> {
    para(3, &[2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045])
}

#[derive(Clone, Copy)]
pub struct Hdr {
    pub major: u8,
    pub class: [u8; 4],
    pub space: [u8; 4],
    pub pcs: [u8; 4],
}

impl Default for Hdr {
    fn default() -> Self {
        Hdr {
            major: 4,
            class: *b"mntr",
            space: *b"RGB ",
            pcs: *b"XYZ ",
        }
    }
}

pub fn header(h: &Hdr, size: u32) -> Vec<u8> {
    let mut v = vec![0u8; 128];
    v[..4].copy_from_slice(&size.to_be_bytes());
    v[8] = h.major;
    v[9] = 0x20;
    v[12..16].copy_from_slice(&h.class);
    v[16..20].copy_from_slice(&h.space);
    v[20..24].copy_from_slice(&h.pcs);
    v[36..40].copy_from_slice(b"acsp");
    v
}

pub fn table_end(n: usize) -> usize {
    132 + 12 * n
}

/// A profile whose table says what it says: each tag is a signature, an
/// absolute offset and a size, and `body` begins at the end of the table.
pub fn build_raw(h: &Hdr, table: &[([u8; 4], u32, u32)], body: &[u8]) -> Vec<u8> {
    let mut v = header(h, (table_end(table.len()) + body.len()) as u32);
    v.extend((table.len() as u32).to_be_bytes());
    for (s, o, n) in table {
        v.extend(s);
        v.extend(o.to_be_bytes());
        v.extend(n.to_be_bytes());
    }
    v.extend(body);
    v
}

/// A profile with each tag's data laid out in turn, each padded to four.
pub fn build(h: &Hdr, tags: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut at = table_end(tags.len());
    let mut table = Vec::new();
    let mut body = Vec::new();
    for (s, d) in tags {
        table.push((*s, at as u32, d.len() as u32));
        body.extend(d);
        while body.len() % 4 != 0 {
            body.push(0);
        }
        at = table_end(tags.len()) + body.len();
    }
    build_raw(h, &table, &body)
}

pub type Cols = [[f64; 3]; 3];

/// sRGB's colorants, D50-adapted: red, green, blue.
pub const SRGB: Cols = [
    [0.4360747, 0.2225045, 0.0139322],
    [0.3850649, 0.7168786, 0.0971045],
    [0.1430804, 0.0606169, 0.7141733],
];

/// Display P3's, D50-adapted, as Apple's profile has them.
pub const P3: Cols = [
    [0.5151, 0.2412, -0.0011],
    [0.2920, 0.6922, 0.0419],
    [0.1571, 0.0666, 0.7841],
];

pub fn rgb_tags(c: &Cols, trc: &[u8]) -> Vec<([u8; 4], Vec<u8>)> {
    vec![
        (*b"wtpt", xyz(0.9642, 1.0, 0.8249)),
        (
            *b"chad",
            sf32(&[
                1.0478, 0.0229, -0.0501, 0.0295, 0.9905, -0.0171, -0.0092, 0.0151, 0.7518,
            ]),
        ),
        (*b"rXYZ", xyz(c[0][0], c[0][1], c[0][2])),
        (*b"gXYZ", xyz(c[1][0], c[1][1], c[1][2])),
        (*b"bXYZ", xyz(c[2][0], c[2][1], c[2][2])),
        (*b"rTRC", trc.to_vec()),
        (*b"gTRC", trc.to_vec()),
        (*b"bTRC", trc.to_vec()),
    ]
}

pub fn rgb_profile(c: &Cols, trc: &[u8]) -> Vec<u8> {
    build(&Hdr::default(), &rgb_tags(c, trc))
}

pub fn srgb_like() -> Vec<u8> {
    rgb_profile(&SRGB, &srgb_trc())
}

pub fn p3_like() -> Vec<u8> {
    rgb_profile(&P3, &srgb_trc())
}

pub fn gray_profile(trc: &[u8], pcs: [u8; 4]) -> Vec<u8> {
    let h = Hdr {
        space: *b"GRAY",
        pcs,
        ..Hdr::default()
    };
    build(
        &h,
        &[
            (*b"wtpt", xyz(0.9642, 1.0, 0.8249)),
            (*b"kTRC", trc.to_vec()),
        ],
    )
}

/// Gray, gamma 2.2 (as u8Fixed8 has it), PCS XYZ.
pub fn gray22() -> Vec<u8> {
    gray_profile(&curv_gamma(2.2), *b"XYZ ")
}

// ---- the reference ----

pub fn srgb_enc(v: f64) -> f64 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.0031308 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

pub fn srgb_dec(v: f64) -> f64 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

pub fn inv3(m: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let d = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    let mut o = [[0.0; 3]; 3];
    for (i, row) in o.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            // The cofactor of (j, i), transposed.
            let (r0, r1) = ((j + 1) % 3, (j + 2) % 3);
            let (c0, c1) = ((i + 1) % 3, (i + 2) % 3);
            *v = (m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0]) / d;
        }
    }
    o
}

/// The reference: decode with `eotf`, take the colorants (`c`, one per
/// row here) to XYZ, then to sRGB, clip and encode; 8-bit in, 8-bit out.
pub fn reference(c: &Cols, eotf: &dyn Fn(f64) -> f64, rgb: [u8; 3]) -> [u8; 3] {
    let lin = rgb.map(|v| eotf(v as f64 / 255.0));
    let s = [
        [c[0][0], c[1][0], c[2][0]],
        [c[0][1], c[1][1], c[2][1]],
        [c[0][2], c[1][2], c[2][2]],
    ];
    let d = [
        [SRGB[0][0], SRGB[1][0], SRGB[2][0]],
        [SRGB[0][1], SRGB[1][1], SRGB[2][1]],
        [SRGB[0][2], SRGB[1][2], SRGB[2][2]],
    ];
    let di = inv3(d);
    let xyz = [0, 1, 2].map(|i| s[i][0] * lin[0] + s[i][1] * lin[1] + s[i][2] * lin[2]);
    [0, 1, 2].map(|i| {
        let l = di[i][0] * xyz[0] + di[i][1] * xyz[1] + di[i][2] * xyz[2];
        (srgb_enc(l) * 255.0).round() as u8
    })
}

pub fn near(a: [u8; 3], b: [u8; 3], tol: i32) -> bool {
    a.iter()
        .zip(&b)
        .all(|(x, y)| (*x as i32 - *y as i32).abs() <= tol)
}
