//! The pipeline: read through the turn, convert, premultiply in linear light,
//! box filter by whole factors, bilinear to the exact size, encode.

use crate::Source;
use crate::tables::{DECODE, encode};
use alloc::vec::Vec;
use kaiexif::Transform as Turn;

/// A pixel in linear light, premultiplied: red, green, blue and alpha, each
/// 0 to 65535.
type Px = [u32; 4];

/// A span of a side of the upright picture, as a fraction of pixels: it starts
/// at `a / q` and is `l / q` long. A whole side of `n` pixels is `(0, n, 1)`.
/// The numerators are 128 bits so that nothing a caller allows can wrap them.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Axis {
    pub a: u128,
    pub l: u128,
    pub q: u128,
}

impl Axis {
    pub(crate) fn whole(n: u32) -> Axis {
        Axis {
            a: 0,
            l: u128::from(n),
            q: 1,
        }
    }

    /// The whole pixels the span touches and one more on each side (a bilinear
    /// step reads the neighbours of an edge pixel), within a side of `n`: where
    /// they start and how many (at least one).
    fn envelope(&self, n: usize) -> (usize, usize) {
        let first = ((self.a / self.q) as usize).min(n - 1);
        let lo = first.saturating_sub(1);
        let hi =
            (((self.a + self.l).div_ceil(self.q) as usize).saturating_add(1)).clamp(first + 1, n);
        (lo, hi - lo)
    }
}

struct View<'a> {
    src: &'a [u8],
    sw: usize,
    sh: usize,
    turn: Turn,
    to_srgb: Option<&'a crate::ColorTransform>,
    /// Where the part being read starts in the upright picture.
    off: (usize, usize),
}

impl View<'_> {
    /// The pixel at `(x, y)` of the part being read.
    fn get(&self, x: usize, y: usize) -> Px {
        let (sw, sh) = (self.sw, self.sh);
        let (x, y) = (x + self.off.0, y + self.off.1);
        // Undo the rotation, then the mirror that came before it.
        let (ix, iy) = match self.turn.rotate {
            90 => (y, sh - 1 - x),
            180 => (sw - 1 - x, sh - 1 - y),
            270 => (sw - 1 - y, x),
            _ => (x, y),
        };
        let ix = if self.turn.flip { sw - 1 - ix } else { ix };
        let at = (iy * sw + ix) * 4;
        let p = &self.src[at..at + 4];
        let mut rgb = [p[0], p[1], p[2]];
        if let Some(t) = self.to_srgb {
            rgb = t.pixel(rgb);
        }
        let a = u32::from(p[3]) * 257;
        let m = |c: u8| (u32::from(DECODE[usize::from(c)]) * a + 32767) / 65535;
        [m(rgb[0]), m(rgb[1]), m(rgb[2]), a]
    }
}

/// Where block `m` of `blocks` starts on a side of `n` pixels: the blocks
/// share the side evenly, so none is a thin remainder and the first and the
/// last are alike.
fn bound(m: usize, blocks: usize, n: usize) -> usize {
    (m as u128 * n as u128 / blocks as u128) as usize
}

/// Row `my` of the box-filtered picture, `mw` blocks wide: each pixel the mean
/// of the block it stands for.
fn box_row(v: &View<'_>, size: (usize, usize), grid: (usize, usize), my: usize) -> Vec<Px> {
    let (ow, oh) = size;
    let (mw, mh) = grid;
    let (y0, y1) = (bound(my, mh, oh), bound(my + 1, mh, oh));
    (0..mw)
        .map(|mx| {
            let (x0, x1) = (bound(mx, mw, ow), bound(mx + 1, mw, ow));
            let mut sum = [0u64; 4];
            for y in y0..y1 {
                for x in x0..x1 {
                    for (s, c) in sum.iter_mut().zip(v.get(x, y)) {
                        *s += u64::from(c);
                    }
                }
            }
            let n = ((x1 - x0) * (y1 - y0)) as u64;
            sum.map(|s| ((s + n / 2) / n) as u32)
        })
        .collect()
}

/// For each of `dn` destination pixels across `win` (a span of a side of `n`
/// source pixels, in units of the envelope's start) cut into `blocks`: the
/// block below its centre and the weight of the next block, 16.16, by the
/// distance between the blocks' own centres. Done in 128 bits, so no side a
/// caller allows can wrap it.
fn taps(dn: usize, n: usize, blocks: usize, win: Axis) -> Vec<(usize, u64)> {
    let (dn128, q) = (dn as u128, win.q);
    // Twice each block's centre, so it is whole.
    let centre: Vec<u128> = (0..blocks)
        .map(|m| (bound(m, blocks, n) + bound(m + 1, blocks, n)) as u128)
        .collect();
    (0..dn)
        .map(|d| {
            // Twice the destination pixel's centre on the source, times `dn` and
            // `q`: twice (a + (d + 1/2) l / dn) / q.
            let at = 2 * dn128 * win.a + (2 * d as u128 + 1) * win.l;
            let above = centre.partition_point(|&c| c * dn128 * q <= at);
            if above == 0 || above == blocks {
                return (above.saturating_sub(1), 0);
            }
            let (lo, hi) = (centre[above - 1] * dn128 * q, centre[above] * dn128 * q);
            (above - 1, (((at - lo) << 16) / (hi - lo)) as u64)
        })
        .collect()
}

fn mix(a: u32, b: u32, w: u64) -> u32 {
    ((u64::from(a) * (65536 - w) + u64::from(b) * w + 32768) >> 16) as u32
}

/// Scales the `win` part of the upright picture (`upright` pixels, read
/// through `turn` and `to_srgb`) to `target`, handing each finished row (its
/// index and its RGBA bytes) to `put`.
pub(crate) fn run(
    source: &Source<'_>,
    turn: Turn,
    to_srgb: Option<&crate::ColorTransform>,
    upright: (u32, u32),
    win: (Axis, Axis),
    target: (u32, u32),
    mut put: impl FnMut(usize, &[u8]),
) {
    let (ow, oh) = (upright.0 as usize, upright.1 as usize);
    let (tw, th) = (target.0 as usize, target.1 as usize);
    // The part the span touches, and the span relative to it.
    let (lx, ew) = win.0.envelope(ow);
    let (ly, eh) = win.1.envelope(oh);
    let rel = |w: &Axis, lo: usize| Axis {
        a: w.a.saturating_sub(lo as u128 * w.q),
        ..*w
    };
    let (wx, wy) = (rel(&win.0, lx), rel(&win.1, ly));
    let view = View {
        src: source.rgba,
        sw: source.width as usize,
        sh: source.height as usize,
        turn,
        to_srgb,
        off: (lx, ly),
    };
    // The whole factor each side allows, on its own: a thin picture is reduced
    // along its long side, not read two pixels in a block.
    let factor = |w: &Axis, n: usize| ((w.l / (w.q * n as u128)).max(1)) as usize;
    let (kx, ky) = (factor(&wx, tw), factor(&wy, th));
    let (mw, mh) = (ew.div_ceil(kx), eh.div_ceil(ky));
    let (xs, ys) = (taps(tw, ew, mw, wx), taps(th, eh, mh, wy));
    // The two box rows the bilinear step reads, kept while they are needed.
    let mut rows: Vec<(usize, Vec<Px>)> = Vec::with_capacity(2);
    let mut row = Vec::with_capacity(tw * 4);
    for (y, &(ya, wy)) in ys.iter().enumerate() {
        let yb = (ya + 1).min(mh - 1);
        rows.retain(|(r, _)| *r == ya || *r == yb);
        for r in [ya, yb] {
            if !rows.iter().any(|(n, _)| *n == r) {
                rows.push((r, box_row(&view, (ew, eh), (mw, mh), r)));
            }
        }
        let find = |r: usize| rows.iter().find(|(n, _)| *n == r).map(|(_, v)| v);
        let (Some(top), Some(bottom)) = (find(ya), find(yb)) else {
            unreachable!("both rows were just kept");
        };
        row.clear();
        for &(xa, wx) in &xs {
            let xb = (xa + 1).min(mw - 1);
            let mut px = [0u32; 4];
            for (c, p) in px.iter_mut().enumerate() {
                let t = mix(top[xa][c], top[xb][c], wx);
                let b = mix(bottom[xa][c], bottom[xb][c], wx);
                *p = mix(t, b, wy);
            }
            row.extend_from_slice(&finish(px));
        }
        put(y, &row);
    }
}

/// A premultiplied linear pixel as straight sRGB RGBA8.
fn finish(p: Px) -> [u8; 4] {
    let a = p[3];
    if a == 0 {
        return [0; 4];
    }
    let un = |c: u32| {
        encode(((u64::from(c) * 65535 + u64::from(a) / 2) / u64::from(a)).min(65535) as u32)
    };
    [
        un(p[0]),
        un(p[1]),
        un(p[2]),
        ((a + 128) / 257).min(255) as u8,
    ]
}
