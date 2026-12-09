//! The magnifier's geometry (P6 plan A-3): which part of the screen is shown
//! magnified, where it is drawn, and how a point in it maps back to the
//! screen. Nothing here reads or paints a pixel.
//!
//! - **Modes:** `Full` draws the zoomed part of the screen over the whole
//!   screen; `Lens` draws it in a lens of a given size that sits on the
//!   pointer.
//! - **Zoom:** 100% to 1600% in the steps of [`STEPS`]; a request past either
//!   end stays at the end.
//! - **Following:** the view is centred on the pointer, the text caret or the
//!   keyboard focus, whichever moved last. A caret or focus rectangle that is
//!   off the screen, or has a negative size, is ignored (it moves nothing and
//!   does not become the last); one of 0 x 0 is a point. A rectangle bigger
//!   than the view shows its top-left corner instead of its middle.
//! - **Source:** the screen rectangle that is magnified, `ceil(output / zoom)`
//!   on a side, always inside the screen.
//!
//! All numbers are px, in `i32`; the arithmetic is `i64` inside, so no screen
//! size, point or rectangle overflows it. Every function is total: a 1 x 1 or
//! 0 x 0 screen, a lens bigger than the screen, a point at a corner or far
//! outside, and a zoom asked past either end give a value, never a panic.
//!
//! `no_std`, no alloc, no dependencies.

#![no_std]

/// A point on the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

/// A rectangle on the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    pub const fn right(&self) -> i64 {
        self.x as i64 + self.w as i64
    }

    pub const fn bottom(&self) -> i64 {
        self.y as i64 + self.h as i64
    }

    pub const fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    pub const fn contains(&self, p: Point) -> bool {
        !self.is_empty()
            && p.x >= self.x
            && (p.x as i64) < self.right()
            && p.y >= self.y
            && (p.y as i64) < self.bottom()
    }
}

/// The zoom steps, in percent: 100% to 1600%.
pub const STEPS: [u32; 13] = [
    100, 125, 150, 200, 250, 300, 400, 500, 600, 800, 1000, 1200, 1600,
];

/// How the magnified view is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Over the whole screen.
    Full,
    /// In a lens of this size (px, held to the screen) on the pointer.
    Lens { w: i32, h: i32 },
}

/// What the view follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Follow {
    Pointer,
    Caret,
    Focus,
}

/// The magnifier's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Magnifier {
    screen_w: i32,
    screen_h: i32,
    mode: Mode,
    step: usize,
    pointer: Point,
    /// What the view is centred on: the last thing that moved, as a
    /// rectangle on the screen (a point is 1 x 1).
    target: Rect,
    follow: Follow,
}

fn clamp(v: i64, lo: i64, hi: i64) -> i64 {
    // `hi` may be under `lo` for an empty range: `lo` wins.
    v.min(hi).max(lo)
}

impl Magnifier {
    /// A magnifier of a `screen_w` x `screen_h` screen: full-screen, 100%,
    /// following the pointer, which is at the middle.
    pub fn new(screen_w: i32, screen_h: i32) -> Magnifier {
        let (w, h) = (screen_w.max(0), screen_h.max(0));
        let mid = Point { x: w / 2, y: h / 2 };
        Magnifier {
            screen_w: w,
            screen_h: h,
            mode: Mode::Full,
            step: 0,
            pointer: mid,
            target: Rect::new(mid.x, mid.y, 1, 1),
            follow: Follow::Pointer,
        }
    }

    pub const fn screen(&self) -> Rect {
        Rect::new(0, 0, self.screen_w, self.screen_h)
    }

    pub const fn mode(&self) -> Mode {
        self.mode
    }

    pub const fn follow(&self) -> Follow {
        self.follow
    }

    pub const fn pointer(&self) -> Point {
        self.pointer
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
    }

    /// The screen changed size: what was followed is held to the new one.
    pub fn resize(&mut self, screen_w: i32, screen_h: i32) {
        self.screen_w = screen_w.max(0);
        self.screen_h = screen_h.max(0);
        self.pointer = self.on_screen(self.pointer);
        self.target =
            self.clip(self.target)
                .unwrap_or(Rect::new(self.pointer.x, self.pointer.y, 1, 1));
    }

    // ---- zoom ----

    /// The zoom now, in percent.
    pub const fn percent(&self) -> u32 {
        STEPS[self.step]
    }

    pub const fn at_min(&self) -> bool {
        self.step == 0
    }

    pub const fn at_max(&self) -> bool {
        self.step == STEPS.len() - 1
    }

    pub fn zoom_in(&mut self) {
        self.step = (self.step + 1).min(STEPS.len() - 1);
    }

    pub fn zoom_out(&mut self) {
        self.step = self.step.saturating_sub(1);
    }

    /// The step nearest `percent` (the higher on a tie); under 100 is 100%
    /// and over 1600 is 1600%.
    pub fn set_percent(&mut self, percent: u32) {
        let mut best = 0;
        for (i, &s) in STEPS.iter().enumerate() {
            if percent.abs_diff(s) <= percent.abs_diff(STEPS[best]) {
                best = i;
            }
        }
        self.step = best;
    }

    // ---- what moved ----

    fn on_screen(&self, p: Point) -> Point {
        let max = |n: i32| i64::from((n - 1).max(0));
        Point {
            x: clamp(i64::from(p.x), 0, max(self.screen_w)) as i32,
            y: clamp(i64::from(p.y), 0, max(self.screen_h)) as i32,
        }
    }

    /// `r` cut to the screen, or none when nothing of it is on the screen.
    /// A 0 x 0 rectangle is a point (1 x 1), kept if the screen holds it.
    fn clip(&self, r: Rect) -> Option<Rect> {
        if r.w < 0 || r.h < 0 {
            return None;
        }
        let (w, h) = (i64::from(r.w).max(1), i64::from(r.h).max(1));
        let x0 = i64::from(r.x).max(0);
        let y0 = i64::from(r.y).max(0);
        let x1 = (i64::from(r.x) + w).min(i64::from(self.screen_w));
        let y1 = (i64::from(r.y) + h).min(i64::from(self.screen_h));
        (x0 < x1 && y0 < y1)
            .then(|| Rect::new(x0 as i32, y0 as i32, (x1 - x0) as i32, (y1 - y0) as i32))
    }

    /// The pointer moved to `p` (held to the screen): the view follows it.
    pub fn pointer_moved(&mut self, p: Point) {
        self.pointer = self.on_screen(p);
        self.target = Rect::new(self.pointer.x, self.pointer.y, 1, 1);
        self.follow = Follow::Pointer;
    }

    /// The text caret is at `r`. Returns whether the view follows it now:
    /// not when `r` is off the screen or of a negative size.
    pub fn caret_moved(&mut self, r: Rect) -> bool {
        self.follow_rect(r, Follow::Caret)
    }

    /// The keyboard focus is on `r`; as [`caret_moved`](Self::caret_moved).
    pub fn focus_moved(&mut self, r: Rect) -> bool {
        self.follow_rect(r, Follow::Focus)
    }

    fn follow_rect(&mut self, r: Rect, by: Follow) -> bool {
        match self.clip(r) {
            Some(c) => {
                self.target = c;
                self.follow = by;
                true
            }
            None => false,
        }
    }

    // ---- where things are ----

    /// The lens, in screen px: its size held to the screen's, centred on the
    /// pointer and moved to be wholly on the screen. None in full-screen mode
    /// and for a screen with no room.
    pub fn lens(&self) -> Option<Rect> {
        let Mode::Lens { w, h } = self.mode else {
            return None;
        };
        let (lw, lh) = (
            i64::from(w).clamp(0, i64::from(self.screen_w)),
            i64::from(h).clamp(0, i64::from(self.screen_h)),
        );
        if lw == 0 || lh == 0 {
            return None;
        }
        let x = clamp(
            i64::from(self.pointer.x) - lw / 2,
            0,
            i64::from(self.screen_w) - lw,
        );
        let y = clamp(
            i64::from(self.pointer.y) - lh / 2,
            0,
            i64::from(self.screen_h) - lh,
        );
        Some(Rect::new(x as i32, y as i32, lw as i32, lh as i32))
    }

    /// Where the magnified view is drawn: the whole screen, or the lens.
    pub fn output(&self) -> Rect {
        match self.mode {
            Mode::Full => self.screen(),
            Mode::Lens { .. } => self.lens().unwrap_or_default(),
        }
    }

    /// The part of the screen that is magnified: `ceil(output / zoom)` on a
    /// side, centred on what is followed and moved to lie inside the screen.
    pub fn source(&self) -> Rect {
        let out = self.output();
        if out.is_empty() {
            return Rect::default();
        }
        let pct = i64::from(self.percent());
        let side = |n: i32, screen: i32| {
            ((i64::from(n) * 100 + pct - 1) / pct).clamp(1, i64::from(screen))
        };
        let (sw, sh) = (side(out.w, self.screen_w), side(out.h, self.screen_h));
        let t = self.target;
        let start = |pos: i32, len: i32, src: i64, screen: i32| {
            // A target no bigger than the view is centred; a bigger one
            // shows its start.
            let from = if i64::from(len) <= src {
                i64::from(pos) + i64::from(len) / 2 - src / 2
            } else {
                i64::from(pos)
            };
            clamp(from, 0, i64::from(screen) - src)
        };
        Rect::new(
            start(t.x, t.w, sw, self.screen_w) as i32,
            start(t.y, t.h, sh, self.screen_h) as i32,
            sw as i32,
            sh as i32,
        )
    }

    /// The screen pixel shown at `p`, a point of the output (a screen point
    /// inside the lens, or any in full-screen mode); none outside it.
    pub fn to_source(&self, p: Point) -> Option<Point> {
        let out = self.output();
        let src = self.source();
        if !out.contains(p) {
            return None;
        }
        let pct = i64::from(self.percent());
        let px = |d: i64, from: i32, len: i32| {
            (i64::from(from) + d * 100 / pct).min(i64::from(from) + i64::from(len) - 1) as i32
        };
        Some(Point {
            x: px(i64::from(p.x) - i64::from(out.x), src.x, src.w),
            y: px(i64::from(p.y) - i64::from(out.y), src.y, src.h),
        })
    }

    /// Where the screen pixel `s` is drawn: the first pixel of its zoomed
    /// block, in the output's coordinates, so that [`to_source`](Self::to_source)
    /// of it is `s`. None when `s` is not in the source, or its block starts
    /// past the output (the source is rounded up, so its last row or column
    /// can show only partly, or not at all).
    pub fn to_output(&self, s: Point) -> Option<Point> {
        let out = self.output();
        let src = self.source();
        if !src.contains(s) {
            return None;
        }
        let pct = i64::from(self.percent());
        let at = |s: i32, from: i32, o: i32, len: i32| {
            let d = (i64::from(s) - i64::from(from)) * pct;
            let d = (d + 99) / 100;
            (d < i64::from(len)).then(|| (i64::from(o) + d) as i32)
        };
        Some(Point {
            x: at(s.x, src.x, out.x, out.w)?,
            y: at(s.y, src.y, out.y, out.h)?,
        })
    }
}
