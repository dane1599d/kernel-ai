//! Wallpaper fit modes (P6 plan M-2, "set as wallpaper"): one picture, turned
//! upright and taken to sRGB as [`thumbnail`](crate::thumbnail) does, scaled in
//! linear light, and laid on each screen at that screen's physical size.
//!
//! A [`Screen`] is a rectangle of the desk in logical px (the layout's, as
//! `deskgeom::Rect`; kaithumb takes plain numbers, not that crate), its scale in
//! 120ths (`deskgeom::scale`, 120 is 1.0) and its **physical size** in px,
//! which the caller already has (the mode's pixels): the output is exactly
//! `pw` by `ph`. The size is carried, not derived, because the desk gets the
//! logical rectangle by flooring `physical * 120 / scale`, which no formula
//! inverts exactly (a 3840 x 2160 panel at 1.75 is 2194 x 1234 logical, and
//! `2194 * 210 / 120` is 3839).
//!
//! | mode | what a screen gets |
//! |---|---|
//! | [`Mode::Fill`] | the picture scaled to cover the screen, centre-cropped |
//! | [`Mode::Fit`] | scaled to fit inside it (up or down), centred, the rest the colour given |
//! | [`Mode::Stretch`] | scaled to the screen's size, the aspect not kept |
//! | [`Mode::Center`] | at its logical size, centred, cropped if larger, the rest the colour given |
//! | [`Mode::Tile`] | at its logical size, repeated, wrapping at the right and bottom |
//! | [`Mode::Span`] | one picture across all the screens: it covers the smallest rectangle that holds them, centre-cropped, and each screen shows the part under its own rectangle at its own resolution |
//!
//! For `Center` and `Tile`, **one picture pixel is one logical px**: the picture
//! is scaled to `round(size * scale / 120)` device px, so on a desk of mixed
//! scales it is the same apparent size on every screen, as everything else
//! the desk draws is (ADR 0005 section 9). (A picture made for a HiDPI screen
//! would want a density hint; there is none yet.) `Tile` repeats with a period
//! of that size, and its phase is the desk's, not the screen's: the pattern
//! starts at the desk's top-left (the smallest `x` and `y` of the screens, which
//! may be negative), each screen's offset in it rounded to a device px, so it is
//! continuous between touching screens of the **same scale** (to the pixel: a
//! screen's physical size is often a pixel more than its rectangle says, and the
//! rounding of the offset takes that up). Between screens of different scales it
//! is not: the period is a whole number of device px (`round(size * scale / 120)`),
//! its rounding error is different on each side, and the next screen starts at
//! the phase its own offset gives, which need not be where its neighbour's
//! pattern ends.
//!
//! Only `Span` and `Tile` use positions: `Tile` for its phase, `Span` for its
//! mapping, and only `Span` checks them: its screens must not overlap
//! (identical rectangles, a mirrored pair, are one screen shown twice and are
//! fine). `Fill`, `Fit`, `Stretch` and `Center` treat each screen on its own,
//! and a mirrored layout gets its wallpaper in every mode. In `Span` the mapping is linear in
//! logical px, so the picture is continuous across screens of different sizes and
//! scales: a screen's edge samples the picture where its neighbour's begins (the
//! picture is sampled at fractions of a pixel, never rounded to a source pixel,
//! which would show as a seam when it is enlarged). A gap between screens
//! simply hides the part of the picture behind it.
//!
//! Alpha is the picture's own and is not composited: `Fit` and `Center` fill
//! with the colour given, alpha included (an opaque theme colour is the usual).
//!
//! Bounds, all checked before anything is made: [`Limits::max_screens`] screens;
//! each screen 1 to 2^20 logical px a side, at a scale of 1 to 1200 (1/120 to
//! 10.0), 1 to [`Limits::max_side`] physical px a side (the same ceiling the
//! picture's sides have); at most [`Limits::max_wallpaper`] physical px over
//! all the screens (2^26: eight 4K screens); the picture within the thumbnail's
//! own ceilings. Memory is the outputs (4 bytes a pixel: two 4K screens are
//! 66.4 MB) and, while one screen is made, one pair of box rows and the taps
//! (about 93 bytes a column and 93 a row at 8K, under 1 MB); nothing else,
//! `Tile` included, which renders its first period into the output and copies
//! it within the output. Work is the output's pixels plus the part of the
//! picture each screen reads.

use crate::scale::{self, Axis};
use crate::{Ceiling, ColorTransform, Error, Limits, Orientation, Source, Thumb, prepare};
use alloc::vec::Vec;

/// One screen: its rectangle on the desk in logical px (`x` and `y` may be
/// negative), its scale in 120ths, and its size in physical px.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Screen {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub scale: u32,
    /// The physical size of the output, as the mode has it.
    pub pw: u32,
    pub ph: u32,
}

/// How the picture is laid on the screens. The colours are straight RGBA8.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Fill,
    /// Fit inside, the rest this colour (the theme's).
    Fit([u8; 4]),
    Stretch,
    /// At its logical size, the rest this colour.
    Center([u8; 4]),
    Tile,
    Span,
}

/// The largest position or size of a screen, in logical px.
const MAX_COORD: i32 = 1 << 20;
/// The largest scale, in 120ths: 10.0.
const MAX_SCALE: u32 = 1200;

/// The screens' physical sizes, after checking them. Positions are checked for
/// overlap only when `span` is.
fn check(screens: &[Screen], limits: &Limits, span: bool) -> Result<Vec<(u32, u32)>, Error> {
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
        if s.scale == 0 || s.scale > MAX_SCALE || s.pw == 0 || s.ph == 0 {
            return Err(Error::Screen);
        }
        if s.pw.max(s.ph) > limits.max_side {
            return Err(Error::TooBig(Ceiling::Side));
        }
        total = total
            .checked_add(u64::from(s.pw) * u64::from(s.ph))
            .filter(|t| *t <= limits.max_wallpaper)
            .ok_or(Error::TooBig(Ceiling::Output))?;
        sizes.push((s.pw, s.ph));
    }
    if span {
        for (i, a) in screens.iter().enumerate() {
            for b in &screens[i + 1..] {
                let same = (a.x, a.y, a.w, a.h) == (b.x, b.y, b.w, b.h);
                let apart = i64::from(a.x) + i64::from(a.w) <= i64::from(b.x)
                    || i64::from(b.x) + i64::from(b.w) <= i64::from(a.x)
                    || i64::from(a.y) + i64::from(a.h) <= i64::from(b.y)
                    || i64::from(b.y) + i64::from(b.h) <= i64::from(a.y);
                if !same && !apart {
                    return Err(Error::Overlap);
                }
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
    // Raised limits cannot make this wrap: it is a refusal.
    v.try_reserve_exact(px.checked_mul(4).ok_or(Error::TooBig(Ceiling::Output))?)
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

/// `n` scaled to a screen of `scale` (120ths), rounded, at least 1: a picture
/// side in device px at one picture px to a logical px.
fn device(n: u32, scale: u32) -> u64 {
    ((u64::from(n) * u64::from(scale) + 60) / 120).max(1)
}

/// A span `[at, at + len)` of a side of `size` device px that stands for the
/// whole `n`-pixel side of the picture, as source px: `at / size * n` long
/// `len / size * n`.
fn part(n: u32, size: u64, at: u64, len: u64) -> Axis {
    Axis {
        a: u128::from(at) * u128::from(n),
        l: u128::from(len) * u128::from(n),
        q: u128::from(size),
    }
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
    let sizes = check(screens, limits, mode == Mode::Span)?;
    let run = |win: (Axis, Axis), target: (u32, u32), put: &mut dyn FnMut(usize, &[u8])| {
        scale::run(source, turn, to_srgb, (ow, oh), win, target, put);
    };
    // The union of the screens, for a span and for a tile's phase (logical px).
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
                        let sub = |u: &Axis, at: i64, len: i32, from: i64, whole: u64| Axis {
                            a: u.a * u128::from(whole) + u128::from((at - from) as u64) * u.l,
                            l: u128::from(len as u32) * u.l,
                            q: u.q * u128::from(whole),
                        };
                        (
                            sub(&span.0, i64::from(s.x), s.w, ux, uw),
                            sub(&span.1, i64::from(s.y), s.h, uy, uh),
                        )
                    }
                };
                let mut buf = blank(w.checked_mul(h).ok_or(Error::TooBig(Ceiling::Output))?)?;
                run(win, (pw, ph), &mut |y, row| {
                    buf[y * w * 4..(y + 1) * w * 4].copy_from_slice(row);
                });
                buf
            }
            Mode::Fit(colour) => {
                let (fw, fh) = contain(ow, oh, pw, ph);
                let mut buf = solid(
                    w.checked_mul(h).ok_or(Error::TooBig(Ceiling::Output))?,
                    colour,
                )?;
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
                // The picture at one picture px to a logical px, `sw` by `sh`
                // device px; the part of it that is on the screen, centred.
                let (sw, sh) = (device(ow, s.scale), device(oh, s.scale));
                let (cw, ch) = (sw.min(u64::from(pw)), sh.min(u64::from(ph)));
                let win = (
                    part(ow, sw, (sw - cw) / 2, cw),
                    part(oh, sh, (sh - ch) / 2, ch),
                );
                let mut buf = solid(
                    w.checked_mul(h).ok_or(Error::TooBig(Ceiling::Output))?,
                    colour,
                )?;
                let (x0, y0) = ((w - cw as usize) / 2, (h - ch as usize) / 2);
                run(win, (cw as u32, ch as u32), &mut |y, row| {
                    let at = ((y0 + y) * w + x0) * 4;
                    buf[at..at + row.len()].copy_from_slice(row);
                });
                buf
            }
            Mode::Tile => {
                let (sw, sh) = (device(ow, s.scale), device(oh, s.scale));
                // Where this screen's top left is in the pattern: its offset from
                // the desk's, in device px, from the tile's origin.
                let off = |at: i64, from: i64, period: u64| {
                    // Rounded, so a screen whose neighbour's buffer is a pixel more
                    // than its logical rectangle says starts where that one ends.
                    let d = (((at - from) * i64::from(s.scale) + 60) / 120) as u64;
                    d % period
                };
                let (px0, py0) = (off(i64::from(s.x), ux, sw), off(i64::from(s.y), uy, sh));
                let mut buf = blank(w.checked_mul(h).ok_or(Error::TooBig(Ceiling::Output))?)?;
                // The first period of the screen (or all of it, if smaller) is
                // rendered into the output, in at most two runs a side where
                // the pattern wraps; the rest is copied within the output.
                let (lw, lh) = (sw.min(u64::from(pw)), sh.min(u64::from(ph)));
                let runs = |p0: u64, len: u64, period: u64| {
                    let first = len.min(period - p0);
                    let mut v = alloc::vec![(0u64, p0, first)];
                    if first < len {
                        v.push((first, 0, len - first));
                    }
                    v
                };
                for &(oy, ty, ry) in &runs(py0, lh, sh) {
                    for &(ox, tx, rx) in &runs(px0, lw, sw) {
                        let win = (part(ow, sw, tx, rx), part(oh, sh, ty, ry));
                        run(win, (rx as u32, ry as u32), &mut |y, row| {
                            let at = ((oy as usize + y) * w + ox as usize) * 4;
                            buf[at..at + row.len()].copy_from_slice(row);
                        });
                    }
                }
                let period_w = sw as usize;
                if period_w < w {
                    for y in 0..lh as usize {
                        let row = &mut buf[y * w * 4..(y + 1) * w * 4];
                        for x in period_w..w {
                            row.copy_within((x - period_w) * 4..(x - period_w) * 4 + 4, x * 4);
                        }
                    }
                }
                let period_h = sh as usize;
                for y in period_h..h {
                    buf.copy_within(
                        (y - period_h) * w * 4..(y - period_h + 1) * w * 4,
                        y * w * 4,
                    );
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
