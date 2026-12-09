//! Helpers the wallpaper tests share: the reference sampler, pictures, and screens.
#![allow(dead_code, unused_imports)]

pub use kaithumb::wallpaper::{Mode, Screen, wallpaper};
pub use kaithumb::{Limits, Orientation, Source};

pub fn lim() -> Limits {
    Limits::default()
}

pub fn dec(c: u8) -> f64 {
    let v = f64::from(c) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

pub fn enc(l: f64) -> u8 {
    let v = l.clamp(0.0, 1.0);
    let e = if v <= 0.0031308 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (e * 255.0).round() as u8
}

/// A picture of w x h opaque pixels from `f(x, y)`.
pub fn picture(w: u32, h: u32, f: &dyn Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
    let mut v = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let [r, g, b] = f(x, y);
            v.extend([r, g, b, 255]);
        }
    }
    v
}

/// The 6 x 4 picture: a ramp in red along x, in green along y, and a blue that
/// differs by corner, so no two modes can be mistaken for one another.
pub fn p6x4() -> Vec<u8> {
    picture(6, 4, &|x, y| {
        [(x * 50) as u8, (y * 80) as u8, ((x + y) % 2 * 200) as u8]
    })
}

pub fn src(w: u32, h: u32, rgba: &[u8]) -> Source<'_> {
    Source {
        width: w,
        height: h,
        rgba,
    }
}

/// A screen whose physical size is the logical one at `scale`, rounded down.
pub fn screen(x: i32, y: i32, w: i32, h: i32, scale: u32) -> Screen {
    let p = |l: i32| (i64::from(l) * i64::from(scale) / 120).max(1) as u32;
    Screen {
        x,
        y,
        w,
        h,
        scale,
        pw: p(w),
        ph: p(h),
    }
}

pub fn one(mode: Mode, w: i32, h: i32, pic: &[u8], pw: u32, ph: u32) -> Vec<u8> {
    let out = wallpaper(
        &src(pw, ph, pic),
        None,
        None,
        mode,
        &[screen(0, 0, w, h, 120)],
        &lim(),
    )
    .unwrap();
    assert_eq!((out[0].width, out[0].height), (w as u32, h as u32));
    assert_eq!(out[0].rgba.len(), (w * h * 4) as usize);
    out.into_iter().next().unwrap().rgba
}

/// The picture sampled bilinearly (centres at half pixels, edges held) at
/// `(sx, sy)` source pixels, as sRGB.
pub fn sample(pic: &[u8], w: u32, h: u32, sx: f64, sy: f64) -> [u8; 3] {
    let (fx, fy) = (sx - 0.5, sy - 0.5);
    let (ix, iy) = (fx.floor(), fy.floor());
    let (tx, ty) = (fx - ix, fy - iy);
    let at = |x: f64, y: f64, c: usize| {
        let x = (x as i64).clamp(0, i64::from(w) - 1) as usize;
        let y = (y as i64).clamp(0, i64::from(h) - 1) as usize;
        dec(pic[(y * w as usize + x) * 4 + c])
    };
    [0, 1, 2].map(|c| {
        let top = at(ix, iy, c) * (1.0 - tx) + at(ix + 1.0, iy, c) * tx;
        let bot = at(ix, iy + 1.0, c) * (1.0 - tx) + at(ix + 1.0, iy + 1.0, c) * tx;
        enc(top * (1.0 - ty) + bot * ty)
    })
}

/// The reference render of the part `[ax, ax + lx] x [ay, ay + ly]` of the picture
/// (source px) onto `pw` x `ph`.
pub fn reference(pic: &[u8], w: u32, h: u32, win: [f64; 4], pw: u32, ph: u32) -> Vec<u8> {
    let mut v = Vec::new();
    for y in 0..ph {
        for x in 0..pw {
            let sx = win[0] + (f64::from(x) + 0.5) * win[2] / f64::from(pw);
            let sy = win[1] + (f64::from(y) + 0.5) * win[3] / f64::from(ph);
            let [r, g, b] = sample(pic, w, h, sx, sy);
            v.extend([r, g, b, 255]);
        }
    }
    v
}

pub fn near(a: &[u8], b: &[u8], tol: i32, what: &str) {
    assert_eq!(a.len(), b.len(), "{what}");
    let worst = a
        .iter()
        .zip(b)
        .map(|(x, y)| (i32::from(*x) - i32::from(*y)).abs())
        .max()
        .unwrap_or(0);
    assert!(
        worst <= tol,
        "{what}: worst difference {worst} (bound {tol})"
    );
}

pub const BG: [u8; 4] = [20, 30, 40, 255];

pub fn px(buf: &[u8], w: usize, x: usize, y: usize) -> [u8; 4] {
    let at = (y * w + x) * 4;
    [buf[at], buf[at + 1], buf[at + 2], buf[at + 3]]
}

/// A logical position's source coordinates in a span over `u` (x, y, w, h) of a
/// picture of `w` x `h`: the picture covers `u`, centred.
pub fn span_map(w: f64, h: f64, u: [f64; 4]) -> impl Fn(f64, f64) -> (f64, f64) {
    let s = (u[2] / w).max(u[3] / h);
    let (vw, vh) = (u[2] / s, u[3] / s);
    let (x0, y0) = ((w - vw) / 2.0, (h - vh) / 2.0);
    move |lx, ly| (x0 + (lx - u[0]) / s, y0 + (ly - u[1]) / s)
}
