//! Wallpaper fit modes (P6 plan M-2, "set as wallpaper"): one picture, turned
//! upright and taken to sRGB as [`thumbnail`](crate::thumbnail) does, scaled in
//! linear light, and laid on each screen at that screen's physical size.
//!
//! A [`Screen`] is a rectangle of the desk in logical px (the layout's, as
//! `deskgeom::Rect`; kaithumb takes plain numbers, not that crate) and a scale
//! in 120ths (`deskgeom::scale`, 120 is 1.0). Its output is
//! `w * scale / 120` by `h * scale / 120` physical px (at least 1), one RGBA8
//! buffer a screen, in the order given.
//!
//! | mode | what a screen gets |
//! |---|---|
//! | [`Mode::Fill`] | the picture scaled to cover the screen, centre-cropped |
//! | [`Mode::Fit`] | scaled to fit inside it (up or down), centred, the rest the colour given |
//! | [`Mode::Stretch`] | scaled to the screen's size, the aspect not kept |
//! | [`Mode::Center`] | at its own size, centred, cropped if larger, the rest the colour given |
//! | [`Mode::Tile`] | at its own size, repeated from the top left, wrapping at the right and bottom |
//! | [`Mode::Span`] | one picture across all the screens: it covers the smallest rectangle that holds them, centre-cropped, and each screen shows the part under its own rectangle at its own resolution |
//!
//! Every mode but `Span` treats a screen on its own, so position does not
//! matter to it (but screens must still be valid and must not overlap). The
//! picture's own size is in physical px for `Center` and `Tile`: a 100 px picture
//! is 100 device px on any screen, not 100 logical. In `Span` the mapping is
//! linear in logical px, so the picture is continuous across screens of different
//! sizes and scales: a screen's edge samples the picture where its neighbour's
//! begins (the picture is sampled at fractions of a pixel, never rounded to a
//! source pixel, which would show as a seam when it is enlarged). A gap between
//! screens simply hides the part of the picture behind it.
//!
//! Alpha is the picture's own and is not composited: `Fit` and `Center` fill
//! with the colour given, alpha included (an opaque theme colour is the usual).
//!
//! Bounds, all checked before anything is made: [`Limits::max_screens`] screens;
//! each screen 1 to 2^20 logical px a side at a scale of 1 to 1200 (0.01 to
//! 10.0) and at most [`Limits::max_side`] physical px a side; at most
//! [`Limits::max_wallpaper`] physical px over all the screens; the picture
//! within the thumbnail's own ceilings. Memory is the outputs (4 bytes a
//! pixel: two 4K screens are 66.4 MB) and, while one screen is made, one pair of
//! box rows and the taps (about 40 bytes a column and a row, so under 1 MB at
//! 8K); `Tile` also holds one tile, at most as large as that screen's output.
//! Work is the output's pixels plus the part of the picture each screen reads.

use crate::scale::{self, Axis};
use crate::{Ceiling, ColorTransform, Error, Limits, Orientation, Source, Thumb, prepare};
use alloc::vec::Vec;

/// One screen: its rectangle on the desk in logical px (`x` and `y` may be
/// negative) and its scale in 120ths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Screen {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub scale: u32,
}

/// How the picture is laid on the screens. The colours are straight RGBA8.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Fill,
    /// Fit inside, the rest this colour (the theme's).
    Fit([u8; 4]),
    Stretch,
    /// At its own size, the rest this colour.
    Center([u8; 4]),
    Tile,
    Span,
}

/// The largest position or size of a screen, in logical px.
const MAX_COORD: i32 = 1 << 20;
/// The largest scale, in 120ths: 10.0.
const MAX_SCALE: u32 = 1200;

/// The physical size of `s`, after the screen has been checked.
fn physical(s: &Screen) -> (u32, u32) {
    let p = |l: i32| (i64::from(l) * i64::from(s.scale) / 120).max(1) as u32;
    (p(s.w), p(s.h))
}

fn check(screens: &[Screen], limits: &Limits) -> Result<Vec<(u32, u32)>, Error> {
    if screens.is_empty() || screens.len() > limits.max_screens {
        return Err(Error::Screens);
    }
    let mut sizes = Vec::with_capacity(screens.len());
    let mut total = 0u64;
    for s in screens {
        let ok = |v: i32| (-MAX_COORD..=MAX_COORD).contains(&v);
        if s.w <= 0 || s.h <= 0 || s.w > MAX_COORD || s.h > MAX_COORD || !ok(s.x) || !ok(s.y) {
            return Err(Error::Screen);
        }
        if s.scale == 0 || s.scale > MAX_SCALE {
            return Err(Error::Screen);
        }
        let (pw, ph) = physical(s);
        if pw.max(ph) > limits.max_side {
            return Err(Error::TooBig(Ceiling::Side));
        }
        total += u64::from(pw) * u64::from(ph);
        if total > limits.max_wallpaper {
            return Err(Error::TooBig(Ceiling::Output));
        }
        sizes.push((pw, ph));
    }
    for (i, a) in screens.iter().enumerate() {
        for b in &screens[i + 1..] {
            let apart = i64::from(a.x) + i64::from(a.w) <= i64::from(b.x)
                || i64::from(b.x) + i64::from(b.w) <= i64::from(a.x)
                || i64::from(a.y) + i64::from(a.h) <= i64::from(b.y)
                || i64::from(b.y) + i64::from(b.h) <= i64::from(a.y);
            if !apart {
                return Err(Error::Overlap);
            }
        }
    }
    Ok(sizes)
}

/// The spans of an `ow` by `oh` picture that cover a target of `tw` by `th`
/// (any units, only the aspect counts), centred: one axis is whole, the other
/// cropped.
fn cover(ow: u32, oh: u32, tw: u64, th: u64) -> (Axis, Axis) {
    let (ow, oh) = (u128::from(ow), u128::from(oh));
    let (tw, th) = (u128::from(tw), u128::from(th));
    if tw * oh >= th * ow {
        // The target is the wider: all the width, a band of the height.
        let y = Axis {
            a: oh * tw - ow * th,
            l: 2 * ow * th,
            q: 2 * tw,
        };
        (Axis { a: 0, l: ow, q: 1 }, y)
    } else {
        let x = Axis {
            a: ow * th - oh * tw,
            l: 2 * oh * tw,
            q: 2 * th,
        };
        (x, Axis { a: 0, l: oh, q: 1 })
    }
}

/// `n` bytes of RGBA, all `colour`.
fn solid(px: usize, colour: [u8; 4]) -> Result<Vec<u8>, Error> {
    let mut v = Vec::new();
    v.try_reserve_exact(px * 4)
        .map_err(|_| Error::TooBig(Ceiling::Output))?;
    for _ in 0..px {
        v.extend_from_slice(&colour);
    }
    Ok(v)
}

/// A buffer for `px` pixels, to be filled row by row.
fn blank(px: usize) -> Result<Vec<u8>, Error> {
    solid(px, [0; 4])
}

/// The size that fits `ow` by `oh` inside `pw` by `ph` with the aspect kept,
/// enlarging if it must, at least 1 a side.
fn contain(ow: u32, oh: u32, pw: u32, ph: u32) -> (u32, u32) {
    let (ow, oh, pw, ph) = (u64::from(ow), u64::from(oh), u64::from(pw), u64::from(ph));
    let (w, h) = if pw * oh <= ph * ow {
        (pw, (oh * pw + ow / 2) / ow)
    } else {
        ((ow * ph + oh / 2) / oh, ph)
    };
    (w.clamp(1, pw) as u32, h.clamp(1, ph) as u32)
}

/// Lays `source` on `screens` by `mode`; one buffer a screen, in order. See the
/// module docs. `orientation` and `to_srgb` are as for
/// [`thumbnail`](crate::thumbnail).
pub fn wallpaper(
    source: &Source<'_>,
    orientation: Option<Orientation>,
    to_srgb: Option<&ColorTransform>,
    mode: Mode,
    screens: &[Screen],
    limits: &Limits,
) -> Result<Vec<Thumb>, Error> {
    let (turn, (ow, oh)) = prepare(source, orientation, limits)?;
    let sizes = check(screens, limits)?;
    let run = |win: (Axis, Axis), target: (u32, u32), put: &mut dyn FnMut(usize, &[u8])| {
        scale::run(source, turn, to_srgb, (ow, oh), win, target, put);
    };
    // The union of the screens, for a span (in logical px, as 64-bit).
    let (ux, uy) = screens.iter().fold((i64::MAX, i64::MAX), |m, s| {
        (m.0.min(i64::from(s.x)), m.1.min(i64::from(s.y)))
    });
    let (ur, ub) = screens.iter().fold((i64::MIN, i64::MIN), |m, s| {
        (
            m.0.max(i64::from(s.x) + i64::from(s.w)),
            m.1.max(i64::from(s.y) + i64::from(s.h)),
        )
    });
    let (uw, uh) = ((ur - ux) as u64, (ub - uy) as u64);
    let span = cover(ow, oh, uw, uh);

    let mut out = Vec::with_capacity(screens.len());
    for (s, &(pw, ph)) in screens.iter().zip(&sizes) {
        let (w, h) = (pw as usize, ph as usize);
        let rgba = match mode {
            Mode::Stretch | Mode::Fill | Mode::Span => {
                let win = match mode {
                    Mode::Stretch => (Axis::whole(ow), Axis::whole(oh)),
                    Mode::Fill => cover(ow, oh, u64::from(pw), u64::from(ph)),
                    // The screen's part of the union's: the union's span is
                    // `l / q` source px over `uw` logical px.
                    _ => {
                        let part = |u: &Axis, at: i64, len: i32, from: i64, whole: u64| Axis {
                            a: u.a * u128::from(whole) + u128::from((at - from) as u64) * u.l,
                            l: u128::from(len as u32) * u.l,
                            q: u.q * u128::from(whole),
                        };
                        (
                            part(&span.0, i64::from(s.x), s.w, ux, uw),
                            part(&span.1, i64::from(s.y), s.h, uy, uh),
                        )
                    }
                };
                let mut buf = blank(w * h)?;
                run(win, (pw, ph), &mut |y, row| {
                    buf[y * w * 4..(y + 1) * w * 4].copy_from_slice(row);
                });
                buf
            }
            Mode::Fit(colour) => {
                let (fw, fh) = contain(ow, oh, pw, ph);
                let mut buf = solid(w * h, colour)?;
                let (x0, y0) = ((w - fw as usize) / 2, (h - fh as usize) / 2);
                run(
                    (Axis::whole(ow), Axis::whole(oh)),
                    (fw, fh),
                    &mut |y, row| {
                        let at = ((y0 + y) * w + x0) * 4;
                        buf[at..at + row.len()].copy_from_slice(row);
                    },
                );
                buf
            }
            Mode::Center(colour) => {
                let (cw, ch) = (ow.min(pw), oh.min(ph));
                let part = |n: u32, c: u32| Axis {
                    a: u128::from((n - c) / 2),
                    l: u128::from(c),
                    q: 1,
                };
                let mut buf = solid(w * h, colour)?;
                let (x0, y0) = ((w - cw as usize) / 2, (h - ch as usize) / 2);
                run((part(ow, cw), part(oh, ch)), (cw, ch), &mut |y, row| {
                    let at = ((y0 + y) * w + x0) * 4;
                    buf[at..at + row.len()].copy_from_slice(row);
                });
                buf
            }
            Mode::Tile => {
                // The part of the picture the screen can show of one tile.
                let (cw, ch) = (ow.min(pw) as usize, oh.min(ph) as usize);
                let mut tile = blank(cw * ch)?;
                let head = |c: usize| Axis {
                    a: 0,
                    l: c as u128,
                    q: 1,
                };
                run(
                    (head(cw), head(ch)),
                    (cw as u32, ch as u32),
                    &mut |y, row| {
                        tile[y * cw * 4..(y + 1) * cw * 4].copy_from_slice(row);
                    },
                );
                let mut buf = blank(w * h)?;
                for y in 0..h {
                    let src = &tile[(y % oh as usize) * cw * 4..][..cw * 4];
                    let dst = &mut buf[y * w * 4..(y + 1) * w * 4];
                    for (x, d) in dst.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        let sx = x % ow as usize;
                        d.copy_from_slice(&src[sx * 4..sx * 4 + 4]);
                    }
                }
                buf
            }
        };
        out.push(Thumb {
            width: pw,
            height: ph,
            rgba,
        });
    }
    Ok(out)
}
