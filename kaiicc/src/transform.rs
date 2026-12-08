//! The matrix-and-curve transform to sRGB.

use crate::lut::{self, Lut};
use crate::mathf::{abs, pow};
use crate::profile::{Class, Profile, Space};
use crate::{Error, MatrixFault, Unsupported};
use alloc::boxed::Box;
use core::fmt;

type M3 = [[f64; 3]; 3];

/// sRGB's colorants adapted to D50 (Bradford), one per column, as the ICC's
/// own sRGB profiles have them.
pub(crate) const SRGB_D50: M3 = [
    [0.4360747, 0.3850649, 0.1430804],
    [0.2225045, 0.7168786, 0.0606169],
    [0.0139322, 0.0971045, 0.7141733],
];

/// A determinant under this is a plane: s15Fixed16 rounding alone moves a
/// singular matrix's by some 1e-5, and real colorants are above 0.01.
const MIN_DET: f64 = 1e-3;
// The transform multiplies by the colorants and never inverts them, so a
// plane (or imaginary primaries, or a colorant with no luminance) is safe to
// compute with; `Singular` refuses a profile that could not be right, and is not
// needed for safety.

fn det(m: &M3) -> f64 {
    m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
}

/// The inverse, or none when the determinant is too small to trust.
pub(crate) fn inverse(m: &M3) -> Option<M3> {
    let d = det(m);
    if abs(d) < MIN_DET {
        return None;
    }
    let c = |r: usize, s: usize, t: usize, u: usize| m[r][s] * m[t][u] - m[r][u] * m[t][s];
    Some([
        [c(1, 1, 2, 2) / d, -c(0, 1, 2, 2) / d, c(0, 1, 1, 2) / d],
        [-c(1, 0, 2, 2) / d, c(0, 0, 2, 2) / d, -c(0, 0, 1, 2) / d],
        [c(1, 0, 2, 1) / d, -c(0, 0, 2, 1) / d, c(0, 0, 1, 1) / d],
    ])
}

fn mul(a: &M3, b: &M3) -> M3 {
    let mut o = [[0.0; 3]; 3];
    for (i, row) in o.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
        }
    }
    o
}

fn q16(v: f64) -> i32 {
    // The cast saturates; the values are small anyway.
    (if v >= 0.0 {
        v * 65536.0 + 0.5
    } else {
        v * 65536.0 - 0.5
    }) as i32
}

/// A gray value in L* (0 to 100) as luminance Y (0 to 1).
fn lab_l_to_y(l: f64) -> f64 {
    let fy = (l + 16.0) / 116.0;
    if fy > 6.0 / 29.0 {
        fy * fy * fy
    } else {
        (fy - 16.0 / 116.0) * 3.0 * (6.0 / 29.0) * (6.0 / 29.0)
    }
}

/// A transform from a profile's device values to sRGB, for RGBA8.
#[derive(Clone)]
pub struct Transform {
    /// Each channel's 8-bit value to linear light, 16 bits.
    lut: [[u16; 256]; 3],
    /// Linear device RGB to linear sRGB, 16.16.
    m: [[i32; 3]; 3],
    /// Linear light (4096 steps and one) to the sRGB encoding, 16 bits.
    enc: [u16; 4097],
    /// A lookup-table profile's pipeline, which then replaces `lut` and `m`.
    pcs: Option<Box<Lut>>,
}

impl fmt::Debug for Transform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Transform").field("m", &self.m).finish()
    }
}

fn srgb_table() -> [u16; 4097] {
    let mut t = [0u16; 4097];
    for (i, v) in t.iter_mut().enumerate() {
        let x = i as f64 / 4096.0;
        let e = if x <= 0.0031308 {
            12.92 * x
        } else {
            1.055 * pow(x, 1.0 / 2.4) - 0.055
        };
        *v = (e * 65535.0 + 0.5) as u16;
    }
    t
}

impl Transform {
    fn encode(&self, v: i64) -> u8 {
        let v = v.clamp(0, 65535) as usize;
        let (i, f) = (v >> 4, (v & 15) as i32);
        let a = self.enc[i] as i32;
        let b = self.enc[i + 1] as i32;
        let y = a + (b - a) * f / 16;
        ((y * 255 + 32767) / 65535) as u8
    }

    /// One pixel's RGB.
    pub fn pixel(&self, rgb: [u8; 3]) -> [u8; 3] {
        if let Some(l) = &self.pcs {
            return l.linear(rgb).map(|v| self.encode(v));
        }
        let l = [
            self.lut[0][rgb[0] as usize] as i64,
            self.lut[1][rgb[1] as usize] as i64,
            self.lut[2][rgb[2] as usize] as i64,
        ];
        let mut out = [0u8; 3];
        for (o, row) in out.iter_mut().zip(&self.m) {
            let s = row[0] as i64 * l[0] + row[1] as i64 * l[1] + row[2] as i64 * l[2];
            *o = self.encode((s + 32768) >> 16);
        }
        out
    }

    /// Converts an RGBA8 buffer in place. Alpha is left as it is. A buffer
    /// that is not a whole number of pixels is `Error::Buffer`, untouched.
    pub fn apply(&self, rgba: &mut [u8]) -> Result<(), Error> {
        if !rgba.len().is_multiple_of(4) {
            return Err(Error::Buffer);
        }
        let (px, _) = rgba.as_chunks_mut::<4>();
        for p in px {
            let [r, g, b] = self.pixel([p[0], p[1], p[2]]);
            p[0] = r;
            p[1] = g;
            p[2] = b;
        }
        Ok(())
    }
}

impl Profile<'_> {
    /// Builds the transform from this profile's device values to sRGB.
    pub fn to_srgb(&self) -> Result<Transform, Error> {
        let h = self.header();
        if matches!(h.class, Class::Link | Class::Abstract | Class::Named) {
            return Err(Error::Unsupported(Unsupported::Class(h.class)));
        }
        match h.space {
            Space::Rgb => self.rgb(),
            Space::Gray => self.gray(),
            Space::Cmyk => Err(Error::Unsupported(Unsupported::Cmyk)),
            s => Err(Error::Unsupported(Unsupported::Space(s))),
        }
    }

    fn lut_transform(&self) -> Result<Transform, Error> {
        Ok(Transform {
            lut: [[0; 256]; 3],
            m: [[0; 3]; 3],
            enc: srgb_table(),
            pcs: Some(Box::new(lut::build(self)?)),
        })
    }

    fn has_lut(&self) -> bool {
        [b"A2B0", b"A2B1", b"A2B2"]
            .iter()
            .any(|s| self.tag(**s).is_some())
    }

    fn rgb(&self) -> Result<Transform, Error> {
        const NEED: [[u8; 4]; 6] = [*b"rXYZ", *b"gXYZ", *b"bXYZ", *b"rTRC", *b"gTRC", *b"bTRC"];
        let missing = NEED.iter().find(|s| self.tag(**s).is_none());
        if let Some(s) = missing {
            return if self.has_lut() {
                self.lut_transform()
            } else {
                Err(Error::Missing(*s))
            };
        }
        if self.header.pcs != Space::Xyz {
            // Matrix tags cannot say a Lab PCS (scanner and camera profiles
            // have them beside a table); the table can.
            return if self.has_lut() {
                self.lut_transform()
            } else {
                Err(Error::Unsupported(Unsupported::Pcs(self.header.pcs)))
            };
        }
        let cols = [self.xyz(NEED[0])?, self.xyz(NEED[1])?, self.xyz(NEED[2])?];
        let mut s = [[0.0; 3]; 3];
        for (j, c) in cols.iter().enumerate() {
            let v = [c.x, c.y, c.z].map(|v| v as f64 / 65536.0);
            if v.iter().any(|&p| abs(p) > 2.0) {
                return Err(Error::Matrix(MatrixFault::Range));
            }
            for i in 0..3 {
                s[i][j] = v[i];
            }
        }
        if abs(det(&s)) < MIN_DET {
            return Err(Error::Matrix(MatrixFault::Singular));
        }
        let to_srgb = inverse(&SRGB_D50).ok_or(Error::Matrix(MatrixFault::Singular))?;
        let m = mul(&to_srgb, &s);
        let mut lut = [[0u16; 256]; 3];
        for (k, l) in lut.iter_mut().enumerate() {
            let c = self.curve(NEED[3 + k])?;
            for (i, v) in l.iter_mut().enumerate() {
                *v = (c.eval(i as f64 / 255.0) * 65535.0 + 0.5) as u16;
            }
        }
        Ok(Transform {
            lut,
            m: m.map(|r| r.map(q16)),
            enc: srgb_table(),
            pcs: None,
        })
    }

    fn gray(&self) -> Result<Transform, Error> {
        let k = *b"kTRC";
        if self.tag(k).is_none() {
            return if self.has_lut() {
                self.lut_transform()
            } else {
                Err(Error::Missing(k))
            };
        }
        let lab = match self.header.pcs {
            Space::Xyz => false,
            Space::Lab => true,
            // Defensive: `parse` lets only XYZ and Lab through for any class
            // that reaches here.
            p => return Err(Error::Unsupported(Unsupported::Pcs(p))),
        };
        let c = self.curve(k)?;
        let mut l = [0u16; 256];
        for (i, v) in l.iter_mut().enumerate() {
            let t = c.eval(i as f64 / 255.0);
            let y = if lab { lab_l_to_y(t * 100.0) } else { t };
            *v = (y * 65535.0 + 0.5) as u16;
        }
        // D50 white is sRGB's white, so luminance Y is Y in all three.
        let one = q16(1.0);
        Ok(Transform {
            lut: [l, l, l],
            m: [[one, 0, 0]; 3],
            enc: srgb_table(),
            pcs: None,
        })
    }
}
