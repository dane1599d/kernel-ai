//! `Op::Image` drawn as itself: an RGBA8 picture (straight alpha, as kaimedia
//! gives) scaled into a rectangle of the frame and blended over what is there.
//!
//! * Fit: [`Fit::Contain`] keeps the whole picture inside the rectangle,
//!   [`Fit::Cover`] fills it and cuts what overhangs; both keep the aspect and
//!   centre.
//! * Scaling is separable. An axis that shrinks takes the mean of its box, from
//!   at most [`TAPS`] evenly spread samples of it (a box of more is sampled, not
//!   read whole, so the work follows the output and not the source); an axis
//!   that grows or stays is bilinear between its two nearest pixels.
//! * Alpha is premultiplied before it is mixed, so a half-transparent edge keeps
//!   no dark fringe, and the result goes over the canvas as source-over.
//! * Only the pixels of the picture's rectangle that are in the clip and the
//!   canvas are worked out: a picture drawn far larger than the frame costs the
//!   frame's pixels.

use gfx2d::canvas::over;
use gfx2d::{Canvas, Rect};

/// Most samples taken along one axis for one output pixel.
pub const TAPS: usize = 8;
/// The longest side of a picture, in pixels.
pub const MAX_SIDE: u32 = 1 << 16;

/// How a picture sits in its rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// The whole picture, as large as fits.
    Contain,
    /// The rectangle full, as small as does it; the overhang is cut.
    Cover,
}

/// A picture to draw.
#[derive(Clone, Copy, Debug)]
pub struct Img<'a> {
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes, rows top to bottom, straight alpha.
    pub rgba: &'a [u8],
    pub fit: Fit,
}

/// What a source of pictures is asked for each `Op::Image`.
pub trait Images {
    /// The picture named by an `Op::Image`'s `source`, if there is one yet.
    fn image(&self, source: &str) -> Option<Img<'_>>;
}

/// No pictures at all: every image is its placeholder.
pub struct NoImages;

impl Images for NoImages {
    fn image(&self, _: &str) -> Option<Img<'_>> {
        None
    }
}

/// Why a picture was not drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageError {
    /// A side of 0.
    Empty,
    /// A side over [`MAX_SIDE`].
    TooBig,
    /// Fewer bytes than `width * height * 4`.
    Short,
}

impl Img<'_> {
    fn check(&self) -> Result<(), ImageError> {
        if self.width == 0 || self.height == 0 {
            return Err(ImageError::Empty);
        }
        if self.width > MAX_SIDE || self.height > MAX_SIDE {
            return Err(ImageError::TooBig);
        }
        let need = u64::from(self.width) * u64::from(self.height) * 4;
        if (self.rgba.len() as u64) < need {
            return Err(ImageError::Short);
        }
        Ok(())
    }
}

/// The weights of one axis for one output pixel: up to [`TAPS`] source pixels
/// and their weights, which add to 256.
struct Taps {
    at: [u32; TAPS],
    w: [u32; TAPS],
    n: usize,
}

/// Output pixel `o` of `out` along an axis of `src` source pixels.
fn taps(o: i64, out: i64, src: i64) -> Taps {
    let mut t = Taps {
        at: [0; TAPS],
        w: [0; TAPS],
        n: 0,
    };
    if src > out {
        // The box this pixel covers, [lo, hi) of the source; at most TAPS of its
        // pixels, evenly spread, weighted alike.
        let lo = o * src / out;
        let hi = (((o + 1) * src + out - 1) / out).clamp(lo + 1, src);
        let count = hi - lo;
        let n = count.min(TAPS as i64);
        for k in 0..n {
            t.at[k as usize] = (lo + (k * count + count / 2) / n) as u32;
            t.w[k as usize] = 256 / n as u32 + u32::from((k as u32) < 256 % n as u32);
        }
        t.n = n as usize;
    } else {
        // Between pixel centres: the centre of output pixel `o` in source
        // pixels, in 1/256ths, less half a pixel.
        let c = (2 * o + 1) * src * 256 / (2 * out) - 128;
        let (i0, f) = (c.div_euclid(256), c.rem_euclid(256) as u32);
        let at = |i: i64| i.clamp(0, src - 1) as u32;
        t.at[0] = at(i0);
        t.w[0] = 256 - f;
        t.at[1] = at(i0 + 1);
        t.w[1] = f;
        t.n = 2;
    }
    t
}

/// The size `img` is drawn at in a `dw` x `dh` rectangle, saturated to what an
/// i32 holds.
fn target(img: &Img<'_>, dw: i64, dh: i64) -> (i64, i64) {
    let (iw, ih) = (i64::from(img.width), i64::from(img.height));
    let round = |a: i64, b: i64, c: i64| ((a * b * 2 + c) / (2 * c)).max(1);
    // Width-limited when the rectangle is relatively narrower than the picture.
    let narrower = dw * ih <= dh * iw;
    let by_width = match img.fit {
        Fit::Contain => narrower,
        Fit::Cover => !narrower,
    };
    let (tw, th) = if by_width {
        (dw, round(ih, dw, iw))
    } else {
        (round(iw, dh, ih), dh)
    };
    let cap = i64::from(i32::MAX) / 2;
    (tw.min(cap), th.min(cap))
}

/// Draws `img` in `dst` (canvas px) as far as `clip` and the canvas reach.
/// Premultiplied source-over, so the canvas shows through a translucent pixel.
/// A picture that is not what it says (no pixels, too big, a short buffer) is
/// refused before anything is drawn.
pub fn draw(c: &mut Canvas<'_>, dst: Rect, clip: Rect, img: &Img<'_>) -> Result<(), ImageError> {
    img.check()?;
    if dst.is_empty() {
        return Ok(());
    }
    let (dw, dh) = (i64::from(dst.w), i64::from(dst.h));
    let (tw, th) = target(img, dw, dh);
    // Where the scaled picture lies, centred in `dst`; wider than `dst` for Cover.
    let tx = i64::from(dst.x) + (dw - tw).div_euclid(2);
    let ty = i64::from(dst.y) + (dh - th).div_euclid(2);
    let lim = |v: i64| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    let whole = Rect::new(lim(tx), lim(ty), lim(tw), lim(th));
    let seen = whole
        .intersect(&dst)
        .intersect(&clip)
        .intersect(&c.bounds());
    if seen.is_empty() {
        return Ok(());
    }
    let (iw, ih) = (i64::from(img.width), i64::from(img.height));
    for y in seen.y..seen.bottom() {
        let ry = taps(i64::from(y) - ty, th, ih);
        let row = y as usize * c.stride_px as usize;
        for x in seen.x..seen.right() {
            let rx = taps(i64::from(x) - tx, tw, iw);
            let mut acc = [0u32; 4];
            for (&sy, &wy) in ry.at[..ry.n].iter().zip(&ry.w[..ry.n]) {
                for (&sx, &wx) in rx.at[..rx.n].iter().zip(&rx.w[..rx.n]) {
                    let i = (sy as usize * img.width as usize + sx as usize) * 4;
                    let p = &img.rgba[i..i + 4];
                    let a = u32::from(p[3]);
                    let w = wx * wy;
                    // Premultiplied channels, in the order a, r, g, b.
                    acc[0] += w * a;
                    for k in 0..3 {
                        acc[k + 1] += w * ((u32::from(p[k]) * a + 127) / 255);
                    }
                }
            }
            let ch = |v: u32| (v + 32768) >> 16;
            let src = (ch(acc[0]) << 24) | (ch(acc[1]) << 16) | (ch(acc[2]) << 8) | ch(acc[3]);
            let d = &mut c.pixels[row + x as usize];
            *d = over(src, *d);
        }
    }
    Ok(())
}
