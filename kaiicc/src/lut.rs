//! Lookup-table profiles: `lut8Type` (`mft1`), `lut16Type` (`mft2`) and v4's
//! `lutAToBType` (`mAB `), device to PCS, read from `A2B0` (or `A2B1`, `A2B2`
//! when there is no `A2B0`) of an RGB or gray profile, then on to sRGB by the
//! same encode table the matrix transform uses.
//!
//! The pipeline, per pixel, is the ICC's: for `mAB`, the A curves, the CLUT
//! (trilinear), the M curves, the matrix (3x3 and an offset) and the B curves,
//! each optional but in that order (only the combinations the spec allows: B;
//! M, matrix and B; A, CLUT and B; all five). For `lut8` and `lut16` the input
//! tables, the CLUT and the output tables (the matrix those carry applies only
//! to an XYZ input and is not read). The PCS is then decoded by its encoding
//! (XYZ as u1Fixed15; Lab as v4 for `mAB` and `lut8`, as the legacy 16-bit one
//! for `lut16`) and taken from D50 XYZ to linear sRGB. In a version 4 profile
//! an `A2B0` or `A2B2` (perceptual, saturation) maps device black to the
//! reference medium's black, XYZ (0.00336, 0.0034731, 0.00287); the XYZ is
//! scaled per component, `W (X - K) / (W - K)` with W the D50 white, so that
//! black is 0 and white is white. That is a matrix and an offset, folded into
//! the XYZ-to-sRGB step. `A2B1` (colorimetric) and any version 2 table need
//! none. Elements of an `mAB` may share bytes: the offsets and extents are
//! each checked against the tag and nothing is written.
//!
//! What is done once, when the transform is built: the input curves (or tables)
//! are sampled at the 256 values of an 8-bit channel into a grid cell and a
//! fraction, so a pixel finds its CLUT corners without a curve; the M and B
//! curves are tabulated at 4097 points (a `lut16`'s output tables are kept as
//! they are); the CLUT is copied as `u16`. A pixel is then up to 21 integer
//! lerps (a CLUT cell's eight corners, three channels), two small table lookups
//! a channel and one 3x3 product with an offset, with no allocation. The CLUT
//! lerps are integers; the curve tables, the PCS decode and the 3x3 are `f32`
//! (add, multiply and divide only: no library call a pixel).
//!
//! Memory and work are bounded before anything is allocated (an `mAB` is read
//! and checked whole first, and only then are its tables made): every element's
//! offset and extent against the tag, the CLUT's size (a checked product of the
//! grid points and outputs, against the tag and against
//! [`Limits::max_clut`](crate::Limits::max_clut) entries), curve lengths against
//! [`Limits::max_curve`](crate::Limits::max_curve). A transform's heap is the
//! CLUT (2 bytes an entry: a 33-point RGB one is 215 KB; the ceiling's default,
//! 4,194,304 entries, is 8 MiB), 12 KiB of cells, and the M and B tables (24 KiB
//! each, or three `lut16` output tables of up to 4096 entries). The `Transform`
//! itself stays 9.8 KB by value; a LUT one leaves its matrix lookups unused and
//! adds a pointer.
//!
//! Refused by name: [`LutFault`] and the usual `TagShort`, `TagType`,
//! `TooBig`. CMYK profiles are refused before this runs.

use crate::curve::Curve;
use crate::profile::{Profile, Space};
use crate::transform::{SRGB_D50, inverse};
use crate::{Ceiling, Error, Limits, Sig, Unsupported};
use alloc::vec::Vec;

/// Why a LUT tag is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LutFault {
    /// Input or output channels that the profile's colour space (1 for gray,
    /// 3 for RGB in, 3 out) or the elements present do not allow.
    Channels,
    /// Grid points of 0 or 1 (a CLUT needs 2 or more).
    Grid,
    /// A CLUT whose size (grid points to the power of the inputs, times the
    /// outputs) overflows.
    ClutSize,
    /// A precision byte other than 1 or 2.
    Precision,
    /// An input or output table of fewer than 2 or more than 4096 entries.
    Table,
    /// An element offset that is 0 where it is required, not a multiple of 4,
    /// inside the 32-byte header, or whose element runs past the tag; an
    /// element present without the one it needs.
    Offset,
    /// A PCS the table type cannot have (`lut8` with XYZ).
    Pcs,
}

fn be16(d: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([d[at], d[at + 1]])
}

fn be32(d: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]])
}

fn fault(f: LutFault) -> Error {
    Error::Lut(f)
}

/// A sampled curve: `v` is at least 2 points over 0 to 1.
#[derive(Clone, Debug)]
struct Tab(Vec<u16>);

impl Tab {
    /// At `x` (held to 0 to 1), linearly interpolated, in 0 to 1.
    fn eval(&self, x: f32) -> f32 {
        let n = self.0.len();
        let x = if x > 0.0 { x.min(1.0) } else { 0.0 };
        let p = x * (n - 1) as f32;
        let i = (p as usize).min(n - 2);
        let (a, b) = (self.0[i] as f32, self.0[i + 1] as f32);
        (a + (b - a) * (p - i as f32)) / 65535.0
    }
}

/// How the PCS is encoded where the pipeline ends.
#[derive(Clone, Copy, Debug)]
enum Pcs {
    Xyz,
    /// `mAB` and `lut8`: L 0..1 is 0..100, a and b 0..1 are -128..127.
    LabV4,
    /// `lut16`: L 0xFF00 is 100, a and b 0x8000 is 0.
    LabLegacy,
}

/// The CLUT and the cells of the inputs that lead to it.
#[derive(Clone, Debug)]
struct Clut {
    inputs: usize,
    data: Vec<u16>,
    /// Distance in `data` between neighbours along each input.
    stride: [usize; 3],
    /// Per input channel and 8-bit value: the cell's first corner (as an
    /// offset into `data`) and the fraction, 0 to 65536.
    cell: Vec<(usize, i64)>,
}

/// A LUT profile's device-to-sRGB-linear pipeline.
#[derive(Clone, Debug)]
pub(crate) struct Lut {
    clut: Option<Clut>,
    m: Option<[Tab; 3]>,
    matrix: Option<([[f32; 3]; 3], [f32; 3])>,
    b: [Tab; 3],
    pcs: Pcs,
    /// D50 XYZ to linear sRGB.
    out: ([[f32; 3]; 3], [f32; 3]),
}

fn lerp(a: i64, b: i64, f: i64) -> i64 {
    a + (((b - a) * f + 32768) >> 16)
}

impl Lut {
    /// One pixel to linear sRGB, 0 to 65535 a channel.
    pub fn linear(&self, rgb: [u8; 3]) -> [i64; 3] {
        let mut v = match &self.clut {
            Some(c) => c.eval(rgb).map(|x| x as f32 / 65535.0),
            None => rgb.map(|x| x as f32 / 255.0),
        };
        if let (Some(m), Some((mat, off))) = (&self.m, &self.matrix) {
            let w = [0, 1, 2].map(|i| m[i].eval(v[i]));
            v = [0, 1, 2].map(|i| {
                (mat[i][0] * w[0] + mat[i][1] * w[1] + mat[i][2] * w[2] + off[i]).clamp(0.0, 1.0)
            });
        }
        let v = [0, 1, 2].map(|i| self.b[i].eval(v[i]));
        let xyz = match self.pcs {
            Pcs::Xyz => v.map(|x| x * (65535.0 / 32768.0)),
            Pcs::LabV4 => lab(v[0] * 100.0, v[1] * 255.0 - 128.0, v[2] * 255.0 - 128.0),
            Pcs::LabLegacy => lab(
                v[0] * (65535.0 / 65280.0) * 100.0,
                v[1] * (65535.0 / 256.0) - 128.0,
                v[2] * (65535.0 / 256.0) - 128.0,
            ),
        };
        let (s, off) = &self.out;
        [0, 1, 2].map(|i| {
            let l = s[i][0] * xyz[0] + s[i][1] * xyz[1] + s[i][2] * xyz[2] + off[i];
            ((l * 65535.0 + 0.5) as i64).clamp(0, 65535)
        })
    }
}

/// Lab to D50 XYZ.
fn lab(l: f32, a: f32, b: f32) -> [f32; 3] {
    const D50: [f32; 3] = [0.9642, 1.0, 0.8249];
    let fy = (l + 16.0) / 116.0;
    let (fx, fz) = (fy + a / 500.0, fy - b / 200.0);
    let inv = |t: f32| {
        if t > 6.0 / 29.0 {
            t * t * t
        } else {
            3.0 * (6.0 / 29.0) * (6.0 / 29.0) * (t - 4.0 / 29.0)
        }
    };
    [D50[0] * inv(fx), D50[1] * inv(fy), D50[2] * inv(fz)]
}

impl Clut {
    fn eval(&self, rgb: [u8; 3]) -> [i64; 3] {
        let d = &self.data;
        let c = |ch: usize| self.cell[ch * 256 + rgb[ch] as usize];
        let mut out = [0i64; 3];
        if self.inputs == 1 {
            let (o, f) = c(0);
            for (k, v) in out.iter_mut().enumerate() {
                *v = lerp(d[o + k] as i64, d[o + self.stride[0] + k] as i64, f);
            }
            return out;
        }
        let ((o0, f0), (o1, f1), (o2, f2)) = (c(0), c(1), c(2));
        let [s0, s1, s2] = self.stride;
        let base = o0 + o1 + o2;
        for (k, v) in out.iter_mut().enumerate() {
            let at = |a: usize, b: usize, c: usize| d[base + a * s0 + b * s1 + c * s2 + k] as i64;
            let c00 = lerp(at(0, 0, 0), at(0, 0, 1), f2);
            let c01 = lerp(at(0, 1, 0), at(0, 1, 1), f2);
            let c10 = lerp(at(1, 0, 0), at(1, 0, 1), f2);
            let c11 = lerp(at(1, 1, 0), at(1, 1, 1), f2);
            *v = lerp(lerp(c00, c01, f1), lerp(c10, c11, f1), f0);
        }
        out
    }
}

/// The cell of `t` (0 to 1) along an axis of `grid` points, whose neighbours are
/// `stride` apart: the first corner's offset and the fraction.
fn locate(t: f32, grid: usize, stride: usize) -> (usize, i64) {
    let p = (t.clamp(0.0, 1.0) as f64 * (grid - 1) as f64 * 65536.0 + 0.5) as i64;
    let cell = ((p >> 16) as usize).min(grid - 2);
    (cell * stride, p - ((cell as i64) << 16))
}

/// Reads `bytes` of `elem` (1 or 2) bytes an entry as `u16`s (a byte is
/// scaled by 257), into a vector reserved first so that a failure is a refusal.
fn load(d: &[u8], elem: usize, n: usize) -> Result<Vec<u16>, Error> {
    let mut v = Vec::new();
    v.try_reserve_exact(n)
        .map_err(|_| Error::TooBig(Ceiling::Clut))?;
    if elem == 1 {
        v.extend(d[..n].iter().map(|b| u16::from(*b) * 257));
    } else {
        v.extend(
            d[..2 * n]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_be_bytes(*c)),
        );
    }
    Ok(v)
}

/// The PCS reference medium's black: where a v4 perceptual or saturation table
/// puts device black (the ICC's perceptual reference medium, XYZ).
const REF_BLACK: [f64; 3] = [0.00336, 0.0034731, 0.00287];
/// D50, the PCS white.
const D50: [f64; 3] = [0.9642, 1.0, 0.8249];

/// D50 XYZ to linear sRGB, as a matrix and an offset. With `bpc` the XYZ is
/// first scaled so that the reference black is 0 and the white stays: per
/// component `W (X - K) / (W - K)`, which is a matrix and an offset too, so
/// a pixel pays nothing for it.
fn out_matrix(bpc: bool) -> Result<([[f32; 3]; 3], [f32; 3]), Error> {
    let m = inverse(&SRGB_D50).ok_or(Error::Matrix(crate::MatrixFault::Singular))?;
    let s = if bpc {
        [0, 1, 2].map(|i| D50[i] / (D50[i] - REF_BLACK[i]))
    } else {
        [1.0; 3]
    };
    let k = if bpc { REF_BLACK } else { [0.0; 3] };
    let mut mat = [[0.0f32; 3]; 3];
    let mut off = [0.0f32; 3];
    for i in 0..3 {
        for j in 0..3 {
            mat[i][j] = (m[i][j] * s[j]) as f32;
        }
        off[i] = -((0..3).map(|j| m[i][j] * s[j] * k[j]).sum::<f64>()) as f32;
    }
    Ok((mat, off))
}

/// Builds the pipeline from `p`'s `A2B0` (else `A2B1`, `A2B2`).
pub(crate) fn build(p: &Profile<'_>) -> Result<Lut, Error> {
    let (sig, d) = [*b"A2B0", *b"A2B1", *b"A2B2"]
        .iter()
        .find_map(|s| p.tag(*s).map(|d| (*s, d)))
        .ok_or(Error::Unsupported(Unsupported::Class(p.header.class)))?;
    let inputs = match p.header.space {
        Space::Rgb => 3,
        Space::Gray => 1,
        s => return Err(Error::Unsupported(Unsupported::Space(s))),
    };
    let lab = match p.header.pcs {
        Space::Xyz => false,
        Space::Lab => true,
        s => return Err(Error::Unsupported(Unsupported::Pcs(s))),
    };
    if d.len() < 8 {
        return Err(Error::TagShort(sig));
    }
    // A v4 perceptual or saturation table maps device black to the reference
    // medium's black, not to 0: scale it back, as lcms does.
    let bpc = p.header.major >= 4 && (&sig == b"A2B0" || &sig == b"A2B2");
    match &d[..4] {
        b"mft1" => tables(sig, d, 1, inputs, lab, bpc, &p.limits),
        b"mft2" => tables(sig, d, 2, inputs, lab, bpc, &p.limits),
        b"mAB " => mab(sig, d, inputs, lab, bpc, &p.limits),
        _ => Err(Error::TagType(sig)),
    }
}

/// The CLUT's entry count: `grid^inputs * 3`, checked against overflow.
fn clut_entries(grid: &[u8]) -> Result<u64, Error> {
    grid.iter()
        .try_fold(3u64, |a, g| a.checked_mul(u64::from(*g)))
        .ok_or(fault(LutFault::ClutSize))
}

/// `lut8Type` and `lut16Type`.
fn tables(
    sig: Sig,
    d: &[u8],
    elem: usize,
    inputs: usize,
    lab: bool,
    bpc: bool,
    limits: &Limits,
) -> Result<Lut, Error> {
    if d.len() < 48 + 4 * (elem - 1) {
        return Err(Error::TagShort(sig));
    }
    let (i, o, g) = (usize::from(d[8]), usize::from(d[9]), d[10]);
    if i != inputs || o != 3 {
        return Err(fault(LutFault::Channels));
    }
    if g < 2 {
        return Err(fault(LutFault::Grid));
    }
    // From the header alone, before any table is read or made: a `lut8` is
    // Lab only (an XYZ PCS needs the 16-bit encoding).
    let pcs = match (lab, elem) {
        (false, 2) => Pcs::Xyz,
        (false, _) => return Err(fault(LutFault::Pcs)),
        (true, 1) => Pcs::LabV4,
        (true, _) => Pcs::LabLegacy,
    };
    let (n, m, start) = if elem == 2 {
        (usize::from(be16(d, 48)), usize::from(be16(d, 50)), 52)
    } else {
        (256, 256, 48)
    };
    if !(2..=4096).contains(&n) || !(2..=4096).contains(&m) {
        return Err(fault(LutFault::Table));
    }
    if n.max(m) > limits.max_curve {
        return Err(Error::TooBig(Ceiling::Curve));
    }
    let entries = clut_entries(&[g; 3][..inputs])?;
    // Everything the tag says it holds, in bytes: no sum can overflow a u64.
    let total = (start as u64)
        + (inputs * n) as u64 * elem as u64
        + entries * elem as u64
        + (3 * m) as u64 * elem as u64;
    if total > d.len() as u64 {
        return Err(Error::TagShort(sig));
    }
    if entries > limits.max_clut as u64 {
        return Err(Error::TooBig(Ceiling::Clut));
    }
    let entries = entries as usize;
    let g = usize::from(g);
    let clut_at = start + inputs * n * elem;
    let out_at = clut_at + entries * elem;
    let mut stride = [0usize; 3];
    let mut s = 3;
    for c in (0..inputs).rev() {
        stride[c] = s;
        s *= g;
    }
    let mut cell = Vec::new();
    cell.try_reserve_exact(inputs * 256)
        .map_err(|_| Error::TooBig(Ceiling::Clut))?;
    for c in 0..inputs {
        let t = Tab(load(&d[start + c * n * elem..], elem, n)?);
        for b in 0..256 {
            cell.push(locate(t.eval(b as f32 / 255.0), g, stride[c]));
        }
    }
    let b = [0, 1, 2];
    let mut outs = Vec::with_capacity(3);
    for c in b {
        outs.push(Tab(load(&d[out_at + c * m * elem..], elem, m)?));
    }
    let [b0, b1, b2]: [Tab; 3] = outs.try_into().map_err(|_| fault(LutFault::Table))?;
    Ok(Lut {
        clut: Some(Clut {
            inputs,
            data: load(&d[clut_at..], elem, entries)?,
            stride,
            cell,
        }),
        m: None,
        matrix: None,
        b: [b0, b1, b2],
        pcs,
        out: out_matrix(bpc)?,
    })
}

/// A curve element at `at`: the curve and its length padded to four. The
/// element must lie inside `d`.
fn curve_at<'a>(
    sig: Sig,
    d: &'a [u8],
    at: usize,
    limits: &Limits,
) -> Result<(Curve<'a>, usize), Error> {
    if at.checked_add(12).is_none_or(|e| e > d.len()) {
        return Err(fault(LutFault::Offset));
    }
    let len = match &d[at..at + 4] {
        b"curv" => {
            let n = be32(d, at + 8) as usize;
            if n > limits.max_curve {
                return Err(Error::TooBig(Ceiling::Curve));
            }
            12 + 2 * n
        }
        b"para" => match be16(d, at + 8) {
            0 => 16,
            1 => 24,
            2 => 28,
            3 => 32,
            4 => 40,
            f => return Err(Error::Unsupported(Unsupported::Para(f))),
        },
        other => {
            return Err(Error::Unsupported(Unsupported::CurveType([
                other[0], other[1], other[2], other[3],
            ])));
        }
    };
    if at + len > d.len() {
        return Err(fault(LutFault::Offset));
    }
    let c = Curve::parse(sig, &d[at..at + len], limits)?;
    Ok((c, (len + 3) & !3))
}

/// `count` curves one after another from `at`, as views of the tag.
fn curves<'a>(
    sig: Sig,
    d: &'a [u8],
    at: usize,
    count: usize,
    limits: &Limits,
) -> Result<Vec<Curve<'a>>, Error> {
    let mut cur = at;
    let mut v = Vec::with_capacity(count);
    for _ in 0..count {
        let (c, len) = curve_at(sig, d, cur, limits)?;
        v.push(c);
        // The last pad may be missing at the very end of the tag.
        cur = cur.saturating_add(len);
    }
    Ok(v)
}

fn tab_of(c: &Curve<'_>) -> Tab {
    Tab((0..=4096)
        .map(|i| (c.eval(i as f64 / 4096.0) * 65535.0 + 0.5) as u16)
        .collect())
}

fn offset(d: &[u8], at: usize) -> Result<Option<usize>, Error> {
    let o = be32(d, at) as usize;
    if o == 0 {
        return Ok(None);
    }
    if o < 32 || !o.is_multiple_of(4) || o >= d.len() {
        return Err(fault(LutFault::Offset));
    }
    Ok(Some(o))
}

/// `lutAToBType`.
fn mab(
    sig: Sig,
    d: &[u8],
    inputs: usize,
    lab: bool,
    bpc: bool,
    limits: &Limits,
) -> Result<Lut, Error> {
    if d.len() < 32 {
        return Err(Error::TagShort(sig));
    }
    let (i, o) = (usize::from(d[8]), usize::from(d[9]));
    if i != inputs || o != 3 {
        return Err(fault(LutFault::Channels));
    }
    let (ob, omat, om, oclut, oa) = (
        offset(d, 12)?,
        offset(d, 16)?,
        offset(d, 20)?,
        offset(d, 24)?,
        offset(d, 28)?,
    );
    let ob = ob.ok_or(fault(LutFault::Offset))?;
    // M curves and the matrix go together, as do the CLUT and the A curves.
    if om.is_some() != omat.is_some() || oclut.is_some() != oa.is_some() {
        return Err(fault(LutFault::Offset));
    }
    if oclut.is_none() && inputs != 3 {
        return Err(fault(LutFault::Channels));
    }
    // First everything is read and checked, against the tag and the ceilings
    // (a few small vectors of curve views are all this takes); then, and only
    // then, the tables are made.
    let bc = curves(sig, d, ob, 3, limits)?;
    let mut m_curves = None;
    let mut matrix = None;
    if let (Some(om), Some(omat)) = (om, omat) {
        let mc = curves(sig, d, om, 3, limits)?;
        if omat + 48 > d.len() {
            return Err(fault(LutFault::Offset));
        }
        let f = |k: usize| be32(d, omat + 4 * k) as i32 as f32 / 65536.0;
        matrix = Some((
            [[f(0), f(1), f(2)], [f(3), f(4), f(5)], [f(6), f(7), f(8)]],
            [f(9), f(10), f(11)],
        ));
        m_curves = Some(mc);
    }
    // The CLUT: its curves, grid, precision and size, not yet read.
    let mut clut_plan = None;
    if let (Some(oclut), Some(oa)) = (oclut, oa) {
        let ac = curves(sig, d, oa, inputs, limits)?;
        if oclut + 20 > d.len() {
            return Err(fault(LutFault::Offset));
        }
        let grid = &d[oclut..oclut + inputs];
        if grid.iter().any(|g| *g < 2) {
            return Err(fault(LutFault::Grid));
        }
        let prec = usize::from(d[oclut + 16]);
        if prec != 1 && prec != 2 {
            return Err(fault(LutFault::Precision));
        }
        let entries = clut_entries(grid)?;
        let bytes = entries
            .checked_mul(prec as u64)
            .ok_or(fault(LutFault::ClutSize))?;
        if (oclut as u64 + 20).saturating_add(bytes) > d.len() as u64 {
            return Err(Error::TagShort(sig));
        }
        if entries > limits.max_clut as u64 {
            return Err(Error::TooBig(Ceiling::Clut));
        }
        clut_plan = Some((oclut, ac, grid, prec, entries as usize));
    }
    // Elements may share bytes (one curve set as both M and B is a well-formed
    // tag); every one has been bounded by the tag, and reads change nothing.
    let clut = match clut_plan {
        Some((oclut, ac, grid, prec, entries)) => {
            let mut stride = [0usize; 3];
            let mut s = 3;
            for c in (0..inputs).rev() {
                stride[c] = s;
                s *= usize::from(grid[c]);
            }
            let mut cell = Vec::new();
            cell.try_reserve_exact(inputs * 256)
                .map_err(|_| Error::TooBig(Ceiling::Clut))?;
            for (c, curve) in ac.iter().enumerate() {
                for b in 0..256 {
                    let t = curve.eval(b as f64 / 255.0) as f32;
                    cell.push(locate(t, usize::from(grid[c]), stride[c]));
                }
            }
            Some(Clut {
                inputs,
                data: load(&d[oclut + 20..], prec, entries)?,
                stride,
                cell,
            })
        }
        None => None,
    };
    Ok(Lut {
        clut,
        m: m_curves.map(|mc| [tab_of(&mc[0]), tab_of(&mc[1]), tab_of(&mc[2])]),
        matrix,
        b: [tab_of(&bc[0]), tab_of(&bc[1]), tab_of(&bc[2])],
        pcs: if lab { Pcs::LabV4 } else { Pcs::Xyz },
        out: out_matrix(bpc)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clut_whose_size_overflows_is_named() {
        assert_eq!(
            clut_entries(&[255; 16]),
            Err(Error::Lut(LutFault::ClutSize))
        );
        assert_eq!(clut_entries(&[255; 3]), Ok(3 * 255 * 255 * 255));
        assert_eq!(clut_entries(&[2]), Ok(6));
    }
}
