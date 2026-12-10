//! Several screens (H-6, host half). Each screen has a place in one shared
//! logical space and its own scale ([`crate::scale`]); its rectangle there is
//! its physical size in logical px. One is the primary and carries the taskbar.
//!
//! An arrangement is valid when no two screens overlap and they are all joined
//! edge to edge: every screen shares an edge of at least one pixel with another,
//! and the whole is one piece (a corner touch joins nothing). Anything else is
//! snapped, never refused: the primary stays where it was put, and each other
//! screen, nearest to the primary first, goes to the nearest place that touches
//! a screen already placed and overlaps none. Before that, a position more than
//! 2^24 px from the origin on either axis is cut to 2^24, the primary's too,
//! and that counts as snapped.
//!
//! A pointer lives in physical px of its screen ([`Pointer`]). Moving off an
//! edge, it leaves by the first physical px past that edge on its way. Where
//! no screen holds that px, it stops at its own screen's edge, so it never
//! crosses a row or column of an edge that no screen shares. Else it is
//! carried through the shared space to the screen holding the point it was
//! moved to, in that screen's own px, or, where none holds that point, to the
//! nearest px of the screen it left into; so there is no row or column of a
//! shared edge that it cannot cross, however it slants or overshoots.
//!
//! no_std, no alloc: at most [`MAX_SCREENS`] screens, in an array.

use crate::scale::{self, ONE};
use crate::{Point, Rect, TASKBAR};

/// Most screens.
pub const MAX_SCREENS: usize = 8;
/// Most physical px on a side of a screen.
pub const MAX_SIDE: u32 = 16_384;
/// Requested positions are cut to this far from the origin; a cut counts as
/// snapped.
const MAX_AT: i32 = 1 << 24;

/// A screen as the caller found it, and where it would like it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spec {
    pub id: u32,
    /// Physical px.
    pub width: u32,
    pub height: u32,
    /// Across, from the EDID (0 unknown).
    pub width_mm: u32,
    /// The wanted top-left in the shared logical space.
    pub at: Point,
}

/// A screen in an arrangement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Screen {
    pub id: u32,
    /// Physical px.
    pub width: u32,
    pub height: u32,
    /// In 120ths.
    pub scale: u32,
    /// In the shared logical space.
    pub rect: Rect,
}

/// Why an arrangement could not be made or changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// No screens.
    Empty,
    /// More than [`MAX_SCREENS`].
    TooMany,
    /// A side of 0 or past [`MAX_SIDE`].
    Size,
    /// Two screens with one id.
    Duplicate,
    /// The id is not one of the screens.
    Unknown,
    /// The last screen cannot be removed.
    Last,
}

/// A pointer: a screen and physical px on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pointer {
    pub screen: u32,
    pub x: i32,
    pub y: i32,
}

/// The arrangement.
#[derive(Clone, Copy, Debug)]
pub struct Screens {
    list: [Screen; MAX_SCREENS],
    n: usize,
    primary: usize,
    snapped: bool,
}

fn overlap(a: &Rect, b: &Rect) -> bool {
    a.intersect(b).is_some()
}

/// A shared edge of at least one pixel.
fn adjacent(a: &Rect, b: &Rect) -> bool {
    let side = (a.right() == b.x || b.right() == a.x) && a.y < b.bottom() && b.y < a.bottom();
    let flat = (a.bottom() == b.y || b.bottom() == a.y) && a.x < b.right() && b.x < a.right();
    side || flat
}

pub(crate) fn valid(s: &[Screen]) -> bool {
    for (i, a) in s.iter().enumerate() {
        if s[i + 1..].iter().any(|b| overlap(&a.rect, &b.rect)) {
            return false;
        }
    }
    // One piece: grow from the first across shared edges.
    let mut seen = [false; MAX_SCREENS];
    seen[0] = true;
    let mut grew = true;
    while grew {
        grew = false;
        for i in 0..s.len() {
            for j in 0..s.len() {
                if seen[i] && !seen[j] && adjacent(&s[i].rect, &s[j].rect) {
                    seen[j] = true;
                    grew = true;
                }
            }
        }
    }
    seen[..s.len()].iter().all(|&v| v)
}

fn dist2(a: Point, b: Point) -> i64 {
    let (dx, dy) = (
        i64::from(a.x) - i64::from(b.x),
        i64::from(a.y) - i64::from(b.y),
    );
    dx * dx + dy * dy
}

/// Moves every screen but the primary to the nearest valid place, nearest to the
/// primary first. Each one touches a placed screen along at least a pixel and
/// overlaps none, so the result is valid.
fn snap(s: &mut [Screen], primary: usize) {
    let want: [Point; MAX_SCREENS] = core::array::from_fn(|i| {
        s.get(i).map_or(Point::default(), |v| Point {
            x: v.rect.x,
            y: v.rect.y,
        })
    });
    let mut order = [0usize; MAX_SCREENS];
    let mut k = 0;
    for i in 0..s.len() {
        if i != primary {
            order[k] = i;
            k += 1;
        }
    }
    // Nearest the primary's place first (insertion sort; stable, so ties keep
    // the caller's order).
    let p = want[primary];
    for i in 1..k {
        let mut j = i;
        while j > 0 && dist2(want[order[j]], p) < dist2(want[order[j - 1]], p) {
            order.swap(j, j - 1);
            j -= 1;
        }
    }
    let mut placed = [0usize; MAX_SCREENS];
    placed[0] = primary;
    for (np, &i) in (1..).zip(&order[..k]) {
        let (w, h) = (s[i].rect.w, s[i].rect.h);
        let req = want[i];
        let mut best: Option<(i64, Rect)> = None;
        for &j in &placed[..np] {
            let q = s[j].rect;
            // Along a vertical edge the top can be anywhere that overlaps the
            // neighbour by a pixel; the wanted one cut to that, or flush with
            // either end. Likewise along a horizontal edge.
            let ys = [
                req.y.clamp(q.y - h + 1, q.bottom() - 1),
                q.y,
                q.bottom() - h,
            ];
            let xs = [req.x.clamp(q.x - w + 1, q.right() - 1), q.x, q.right() - w];
            let mut try_at = |x: i32, y: i32| {
                let r = Rect::new(x, y, w, h);
                if placed[..np].iter().any(|&o| overlap(&s[o].rect, &r)) {
                    return;
                }
                let c = dist2(Point { x, y }, req);
                if best.is_none_or(|(b, _)| c < b) {
                    best = Some((c, r));
                }
            };
            for y in ys {
                try_at(q.right(), y);
                try_at(q.x - w, y);
            }
            for x in xs {
                try_at(x, q.bottom());
                try_at(x, q.y - h);
            }
        }
        // Right of the screen farthest right, flush with its top, is always
        // free, so a place was found.
        if let Some((_, r)) = best {
            s[i].rect = r;
        }
        placed[np] = i;
    }
}

fn floor_div(a: i64, b: i64) -> i64 {
    a.div_euclid(b)
}

/// The first physical px past a screen's edge on the way from `c`, on the
/// screen, by `d`, a way that goes out of `0..end` on the axes marked `out`.
/// An axis takes `c + 1` steps to reach -1, or `end - c` to reach `end`. The
/// one that reaches it in the smaller share of its move leaves first (the
/// shares compared crosswise, in i64), and the other is where the way is then,
/// cut toward `c`; on a tie that is past its edge too, the corner px. The
/// steps are under 2^15 and `d` under 2^33, so no product passes 2^48.
fn exit(c: [i64; 2], d: [i64; 2], end: [i64; 2], out: [bool; 2]) -> [i64; 2] {
    let steps = |i: usize| if d[i] < 0 { c[i] + 1 } else { end[i] - c[i] };
    let f = if out[0] && (!out[1] || steps(0) * d[1].abs() <= steps(1) * d[0].abs()) {
        0
    } else {
        1
    };
    let o = 1 - f;
    let k = [steps(f), steps(f) * d[o].abs() / d[f].abs()];
    let mut e = [0; 2];
    for (i, k) in [(f, k[0]), (o, k[1])] {
        e[i] = if d[i] < 0 { c[i] - k } else { c[i] + k };
    }
    e
}

impl Screens {
    /// The arrangement of `specs` with `primary` (an id) as the primary: each
    /// position cut to 2^24 px from the origin, then snapped if it is not
    /// valid; [`Screens::snapped`] says whether either moved a screen.
    pub fn new(specs: &[Spec], primary: u32) -> Result<Screens, Error> {
        if specs.is_empty() {
            return Err(Error::Empty);
        }
        if specs.len() > MAX_SCREENS {
            return Err(Error::TooMany);
        }
        let mut list = [Screen::default(); MAX_SCREENS];
        let mut at = None;
        let mut cut = false;
        for (i, sp) in specs.iter().enumerate() {
            if sp.width == 0 || sp.height == 0 || sp.width > MAX_SIDE || sp.height > MAX_SIDE {
                return Err(Error::Size);
            }
            if specs[..i].iter().any(|o| o.id == sp.id) {
                return Err(Error::Duplicate);
            }
            let sc = scale::for_screen(sp.width, sp.width_mm);
            let lg =
                |v: u32| (floor_div(i64::from(v) * i64::from(ONE), i64::from(sc)).max(1)) as i32;
            let (x, y) = (
                sp.at.x.clamp(-MAX_AT, MAX_AT),
                sp.at.y.clamp(-MAX_AT, MAX_AT),
            );
            cut |= (x, y) != (sp.at.x, sp.at.y);
            list[i] = Screen {
                id: sp.id,
                width: sp.width,
                height: sp.height,
                scale: sc,
                rect: Rect::new(x, y, lg(sp.width), lg(sp.height)),
            };
            if sp.id == primary {
                at = Some(i);
            }
        }
        let primary = at.ok_or(Error::Unknown)?;
        let mut me = Screens {
            list,
            n: specs.len(),
            primary,
            snapped: cut,
        };
        if !valid(me.screens()) {
            snap(&mut me.list[..me.n], primary);
            me.snapped = true;
        }
        Ok(me)
    }

    pub fn screens(&self) -> &[Screen] {
        &self.list[..self.n]
    }

    pub fn primary(&self) -> &Screen {
        &self.list[self.primary]
    }

    pub fn get(&self, id: u32) -> Option<&Screen> {
        self.screens().iter().find(|s| s.id == id)
    }

    /// Whether any screen was moved: when made, its position cut to 2^24 px
    /// from the origin or snapped to make the arrangement valid; or snapped
    /// after the last removal.
    pub fn snapped(&self) -> bool {
        self.snapped
    }

    /// The screen holding a point of the shared space.
    pub fn locate(&self, p: Point) -> Option<&Screen> {
        self.screens().iter().find(|s| s.rect.contains(p))
    }

    /// Makes `id` the primary.
    pub fn set_primary(&mut self, id: u32) -> Result<(), Error> {
        self.primary = self.index(id).ok_or(Error::Unknown)?;
        Ok(())
    }

    fn index(&self, id: u32) -> Option<usize> {
        self.screens().iter().position(|s| s.id == id)
    }

    /// The work area of the primary: its rectangle above the taskbar.
    pub fn work_area(&self) -> Rect {
        let r = self.primary().rect;
        Rect::new(r.x, r.y, r.w, (r.h - TASKBAR).max(1))
    }

    /// A screen has gone. Returns it, so the caller can [`Screens::rehome`] what
    /// was on it. If it was the primary the nearest remaining one is. The rest
    /// are snapped together again if its going left a gap. The last screen is
    /// never removed.
    pub fn remove(&mut self, id: u32) -> Result<Screen, Error> {
        let i = self.index(id).ok_or(Error::Unknown)?;
        if self.n == 1 {
            return Err(Error::Last);
        }
        let gone = self.list[i];
        for j in i..self.n - 1 {
            self.list[j] = self.list[j + 1];
        }
        self.n -= 1;
        self.list[self.n] = Screen::default();
        if self.primary == i {
            let c = Point {
                x: gone.rect.x + gone.rect.w / 2,
                y: gone.rect.y + gone.rect.h / 2,
            };
            let near = |s: &Screen| {
                let r = &s.rect;
                dist2(
                    c,
                    Point {
                        x: r.x + r.w / 2,
                        y: r.y + r.h / 2,
                    },
                )
            };
            self.primary = (0..self.n)
                .min_by_key(|&j| near(&self.list[j]))
                .unwrap_or(0);
        } else if self.primary > i {
            self.primary -= 1;
        }
        self.snapped = false;
        if !valid(self.screens()) {
            let p = self.primary;
            snap(&mut self.list[..self.n], p);
            self.snapped = true;
        }
        Ok(gone)
    }

    /// Where a window that was on a screen of rectangle `old` goes when it is
    /// gone: on the primary's work area, at the same relative place, as large as
    /// fits, and wholly inside.
    pub fn rehome(&self, old: Rect, win: Rect) -> Rect {
        let work = self.work_area();
        let w = win.w.clamp(1, work.w);
        let h = win.h.clamp(1, work.h);
        // Cut to i32 in i64: a window far off the old screen lands at an edge of
        // the primary, not at a wrapped number.
        let rel = |v: i32, from: i32, size: i32, to: i32, to_size: i32| {
            let off = i64::from(v) - i64::from(from);
            let at = i64::from(to) + floor_div(off * i64::from(to_size), i64::from(size.max(1)));
            at.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
        };
        let x = rel(win.x, old.x, old.w, work.x, work.w);
        let y = rel(win.y, old.y, old.h, work.y, work.h);
        Rect::new(
            x.clamp(work.x, work.right() - w),
            y.clamp(work.y, work.bottom() - h),
            w,
            h,
        )
    }

    /// The shared-space point under a pointer. Physical px past the last whole
    /// logical px (column 2559 of 2560 at 1.5) belong to that last one, so a
    /// pointer on its screen is at a point of that screen, not its neighbour's.
    pub fn shared(&self, p: Pointer) -> Option<Point> {
        let s = self.get(p.screen)?;
        let at = |v: i32, from: i32, size: i32| {
            let l = floor_div(i64::from(v) * i64::from(ONE), i64::from(s.scale))
                .min(i64::from(size) - 1);
            (i64::from(from) + l).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
        };
        Some(Point {
            x: at(p.x, s.rect.x, s.rect.w),
            y: at(p.y, s.rect.y, s.rect.h),
        })
    }

    /// The pointer at a shared-space point, in that screen's own px.
    pub fn pointer_at(&self, p: Point) -> Option<Pointer> {
        let s = self.locate(p)?;
        Some(self.on(s, i64::from(p.x), i64::from(p.y), false, false))
    }

    /// Physical px on `s` of a shared-space point, cut to the screen: the first
    /// physical px of that logical px, or with `last_x` (`last_y`) the last
    /// across (down). The last logical px also owns the physical px past it
    /// (see [`Screens::shared`]).
    fn on(&self, s: &Screen, x: i64, y: i64, last_x: bool, last_y: bool) -> Pointer {
        let (sc, one) = (i64::from(s.scale), i64::from(ONE));
        let ph = |v: i64, from: i32, size: i32, side: u32, last: bool| {
            let l = v - i64::from(from);
            let p = if !last {
                // ceil(l * sc / one): the floor is a px of logical l - 1
                // wherever l * sc / one is not whole (1.25, 1.5).
                floor_div(l * sc + one - 1, one)
            } else if l + 1 >= i64::from(size) {
                i64::from(side) - 1
            } else {
                // ceil((l + 1) * sc / one) - 1
                floor_div((l + 1) * sc - 1, one)
            };
            p.clamp(0, i64::from(side) - 1) as i32
        };
        Pointer {
            screen: s.id,
            x: ph(x, s.rect.x, s.rect.w, s.width, last_x),
            y: ph(y, s.rect.y, s.rect.h, s.height, last_y),
        }
    }

    /// The pointer moved by `dx`, `dy` physical px of its screen. Inside the
    /// screen it just moves. Off it, it leaves by the first physical px past
    /// the edge on its way (the edge of its logical px, for a side under one).
    /// Where no screen holds that px it stops at its own screen's edge: it
    /// never jumps across a row or column of an edge that no screen shares.
    /// Else it is carried through the shared space onto the screen that holds
    /// the point it was moved to, or, where none does, onto the nearest px of
    /// the screen holding that first px. Entering from the right or below, it
    /// is on the last physical px of its logical px, so one px back crosses
    /// again. A pointer on a screen that is gone goes to the primary's
    /// top-left.
    pub fn move_by(&self, p: Pointer, dx: i32, dy: i32) -> Pointer {
        let Some(s) = self.get(p.screen) else {
            return self.on(
                self.primary(),
                i64::from(self.primary().rect.x),
                i64::from(self.primary().rect.y),
                false,
                false,
            );
        };
        let side = [i64::from(s.width), i64::from(s.height)];
        let n = [
            i64::from(p.x) + i64::from(dx),
            i64::from(p.y) + i64::from(dy),
        ];
        if (0..2).all(|i| n[i] >= 0 && n[i] < side[i]) {
            return Pointer {
                screen: p.screen,
                x: n[0] as i32,
                y: n[1] as i32,
            };
        }
        let stay = Pointer {
            screen: s.id,
            x: n[0].clamp(0, side[0] - 1) as i32,
            y: n[1].clamp(0, side[1] - 1) as i32,
        };
        let (sc, one) = (i64::from(s.scale), i64::from(ONE));
        let (from, size) = ([s.rect.x, s.rect.y], [s.rect.w, s.rect.h]);
        // Where each axis leaves its own logical px: at -1, and at the first
        // physical px whose logical px is past them; that is the side, or past
        // it for a side under one logical px (its rect is still one px).
        let end: [i64; 2] = core::array::from_fn(|i| {
            side[i].max(floor_div(i64::from(size[i]) * sc + one - 1, one))
        });
        let out: [bool; 2] = core::array::from_fn(|i| n[i] < 0 || n[i] >= end[i]);
        if out == [false, false] {
            return stay;
        }
        // The shared-space point of a physical px: one on the screen maps as
        // in `shared`, so px past the last whole logical px stay in its rect.
        let at = |v: [i64; 2]| -> [i64; 2] {
            core::array::from_fn(|i| {
                let l = floor_div(v[i] * one, sc);
                let l = if (0..side[i]).contains(&v[i]) {
                    l.min(i64::from(size[i]) - 1)
                } else {
                    l
                };
                i64::from(from[i]) + l
            })
        };
        // Neither point is in the pointer's own rect (an axis is past it), so
        // the screen holding one is another.
        let holder = |l: [i64; 2]| {
            self.screens().iter().find(|t| {
                let r = &t.rect;
                l[0] >= i64::from(r.x)
                    && l[0] < i64::from(r.right())
                    && l[1] >= i64::from(r.y)
                    && l[1] < i64::from(r.bottom())
            })
        };
        // From where it is, on its screen.
        let c = [
            i64::from(p.x).clamp(0, side[0] - 1),
            i64::from(p.y).clamp(0, side[1] - 1),
        ];
        let Some(via) = holder(at(exit(c, [n[0] - c[0], n[1] - c[1]], end, out))) else {
            return stay;
        };
        let [lx, ly] = at(n);
        if let Some(t) = holder([lx, ly]) {
            return self.on(t, lx, ly, dx < 0, dy < 0);
        }
        // Past every screen: the nearest px of the one it left into, so a
        // point past its right or bottom edge is on its last physical px.
        let cut = |v: i64, from: i32, size: i32, back: bool| {
            let (lo, hi) = (i64::from(from), i64::from(from) + i64::from(size) - 1);
            if v > hi {
                (hi, true)
            } else if v < lo {
                (lo, false)
            } else {
                (v, back)
            }
        };
        let (x, last_x) = cut(lx, via.rect.x, via.rect.w, dx < 0);
        let (y, last_y) = cut(ly, via.rect.y, via.rect.h, dy < 0);
        self.on(via, x, y, last_x, last_y)
    }
}
