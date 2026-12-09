//! Zoom, position and pan of one image in one window.

use crate::Orientation;

/// 100%: zoom is in millionths.
pub const ONE: i64 = 1_000_000;
/// 1%.
pub const MIN_ZOOM: i64 = ONE / 100;
/// 3200%.
pub const MAX_ZOOM: i64 = ONE * 32;
/// How much of the image a pan leaves in the window along each axis, at
/// least: 64 px, or the window's size if it is smaller.
pub const KEEP: i64 = 64;

/// The furthest an anchor is read from the window's origin, in px.
const REACH: i64 = 1 << 40;

/// A rectangle in window coordinates (the image's may start off the window).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i64,
    pub y: i64,
    pub w: i64,
    pub h: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// As large as fits the window, never past 100%, centred; follows the
    /// window.
    Fit,
    /// At `zoom`, the image's top-left `off` from the window's.
    Zoom,
}

/// One image in one window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct View {
    image_w: u32,
    image_h: u32,
    /// As stored in the file (Exif), and the quarter turns clockwise the
    /// person added on top, 0 to 3; kept apart so the two can be told apart.
    exif: Orientation,
    turns: u8,
    win_w: u32,
    win_h: u32,
    mode: Mode,
    zoom: i64,
    off_x: i64,
    off_y: i64,
}

/// `a * b / c`, rounded to the nearest, half away from zero (`c` > 0).
fn mul_div(a: i64, b: i64, c: i64) -> i64 {
    let n = i128::from(a) * i128::from(b);
    let c = i128::from(c);
    let half = c / 2;
    let q = if n >= 0 {
        (n + half) / c
    } else {
        -((-n + half) / c)
    };
    q.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}

/// An axis' offset: centred when the image fits the window, else anywhere
/// that leaves at least [`KEEP`] px of it in the window.
fn clamp_axis(off: i64, size: i64, win: i64) -> i64 {
    if size <= win {
        return (win - size) / 2;
    }
    let keep = KEEP.min(win);
    off.clamp(keep - size, win - keep)
}

impl View {
    /// A view of nothing, in a `win_w` x `win_h` window.
    pub const fn new(win_w: u32, win_h: u32) -> View {
        View {
            image_w: 0,
            image_h: 0,
            exif: Orientation::NORMAL,
            turns: 0,
            win_w,
            win_h,
            mode: Mode::Fit,
            zoom: ONE,
            off_x: 0,
            off_y: 0,
        }
    }

    /// Shows a `w` x `h` image whose Exif orientation is `exif` (0 when the
    /// file has none): fitted, with no turns of the person's. An orientation
    /// that is not 1 to 8 (0 for none included) is read as 1; the answer says
    /// whether it was 1 to 8.
    pub fn open(&mut self, w: u32, h: u32, exif: u32) -> bool {
        let valid = Orientation::from_exif(exif);
        *self = View {
            image_w: w,
            image_h: h,
            exif: valid.unwrap_or(Orientation::NORMAL),
            turns: 0,
            ..View::new(self.win_w, self.win_h)
        };
        valid.is_some()
    }

    /// The orientation the picture is shown in: the file's, then the turns.
    pub const fn orientation(&self) -> Orientation {
        self.exif.rotated(self.turns as i32)
    }

    /// The image's size on the screen, before zoom.
    pub const fn size(&self) -> (u32, u32) {
        self.orientation().size(self.image_w, self.image_h)
    }

    pub const fn window(&self) -> (u32, u32) {
        (self.win_w, self.win_h)
    }

    /// Whether there is nothing to show: no image, or a window with no room.
    pub const fn is_empty(&self) -> bool {
        let (w, h) = self.size();
        w == 0 || h == 0 || self.win_w == 0 || self.win_h == 0
    }

    /// The zoom now, in millionths of 100%.
    pub fn zoom(&self) -> i64 {
        match self.mode {
            Mode::Fit => self.fit_zoom(),
            Mode::Zoom => self.zoom,
        }
    }

    pub fn is_fit(&self) -> bool {
        self.mode == Mode::Fit
    }

    pub fn at_min(&self) -> bool {
        self.zoom() <= MIN_ZOOM
    }

    pub fn at_max(&self) -> bool {
        self.zoom() >= MAX_ZOOM
    }

    /// The zoom that fits the whole image in the window: not past 100%, and
    /// not under 1% (a very long image in a small window overflows it).
    pub fn fit_zoom(&self) -> i64 {
        let (w, h) = self.size();
        if w == 0 || h == 0 || self.win_w == 0 || self.win_h == 0 {
            return ONE;
        }
        let across = mul_div(i64::from(self.win_w), ONE, i64::from(w));
        let down = mul_div(i64::from(self.win_h), ONE, i64::from(h));
        // Rounded down, so the image is never a pixel too big for the window.
        let z = across.min(down);
        let z = if mul_div(i64::from(w), z, ONE) > i64::from(self.win_w)
            || mul_div(i64::from(h), z, ONE) > i64::from(self.win_h)
        {
            z - 1
        } else {
            z
        };
        z.clamp(MIN_ZOOM, ONE)
    }

    /// The length on the screen of `n` image px at the zoom now: at least 1
    /// for a non-empty side.
    fn scaled(&self, n: u32) -> i64 {
        if n == 0 {
            return 0;
        }
        mul_div(i64::from(n), self.zoom(), ONE).max(1)
    }

    /// Where the image is in the window, and how big.
    pub fn rect(&self) -> Rect {
        let (w, h) = self.size();
        let (dw, dh) = (self.scaled(w), self.scaled(h));
        let (x, y) = match self.mode {
            Mode::Fit => (
                (i64::from(self.win_w) - dw) / 2,
                (i64::from(self.win_h) - dh) / 2,
            ),
            Mode::Zoom => (
                clamp_axis(self.off_x, dw, i64::from(self.win_w)),
                clamp_axis(self.off_y, dh, i64::from(self.win_h)),
            ),
        };
        Rect { x, y, w: dw, h: dh }
    }

    /// The window changed size: a fitted image refits, a zoomed one keeps its
    /// zoom and its centre.
    pub fn resize(&mut self, win_w: u32, win_h: u32) {
        if self.mode == Mode::Zoom {
            let r = self.rect();
            let (cx, cy) = (
                r.x + r.w / 2 - i64::from(self.win_w) / 2,
                r.y + r.h / 2 - i64::from(self.win_h) / 2,
            );
            self.win_w = win_w;
            self.win_h = win_h;
            self.off_x = i64::from(win_w) / 2 + cx - r.w / 2;
            self.off_y = i64::from(win_h) / 2 + cy - r.h / 2;
            self.settle();
        } else {
            self.win_w = win_w;
            self.win_h = win_h;
        }
    }

    /// Back to fit.
    pub fn fit(&mut self) {
        self.mode = Mode::Fit;
    }

    /// 100%, the window's middle over the image's middle (or over the point
    /// `anchor` of the window, when there is one).
    pub fn actual_size(&mut self, anchor: Option<(i64, i64)>) {
        self.zoom_to(ONE, anchor);
    }

    /// One step in, 1.25x, the image point under `anchor` staying under it
    /// (the window's middle when none). Past 3200% it stays at 3200%.
    pub fn zoom_in(&mut self, anchor: Option<(i64, i64)>) {
        let z = self.zoom();
        let mut next = mul_div(z, 5, 4).max(z + 1);
        if z < ONE && next > ONE {
            next = ONE;
        }
        self.zoom_to(next, anchor);
    }

    /// One step out, 0.8x; not under 1%.
    pub fn zoom_out(&mut self, anchor: Option<(i64, i64)>) {
        let z = self.zoom();
        let mut next = mul_div(z, 4, 5).min(z - 1);
        if z > ONE && next < ONE {
            next = ONE;
        }
        self.zoom_to(next, anchor);
    }

    /// Zooms to `z` (held between 1% and 3200%) about `anchor`, a point of
    /// the window, or its middle.
    pub fn zoom_to(&mut self, z: i64, anchor: Option<(i64, i64)>) {
        if self.is_empty() {
            return;
        }
        let (px, py) = anchor.unwrap_or((i64::from(self.win_w) / 2, i64::from(self.win_h) / 2));
        // A pointer far off the window is read as at the edge of a huge one.
        let (px, py) = (px.clamp(-REACH, REACH), py.clamp(-REACH, REACH));
        let old = self.zoom();
        let r = self.rect();
        let z = z.clamp(MIN_ZOOM, MAX_ZOOM);
        // The image point under the anchor stays under it.
        self.off_x = px - mul_div(px - r.x, z, old);
        self.off_y = py - mul_div(py - r.y, z, old);
        self.zoom = z;
        self.mode = Mode::Zoom;
        self.settle();
    }

    /// Moves the image by `dx`, `dy` px, held so some of it stays in the
    /// window. A fitted image does not move.
    pub fn pan(&mut self, dx: i64, dy: i64) {
        if self.mode == Mode::Fit {
            return;
        }
        let r = self.rect();
        self.off_x = r.x.saturating_add(dx);
        self.off_y = r.y.saturating_add(dy);
        self.settle();
    }

    /// Turned a quarter turn clockwise, about the image's middle.
    pub fn rotate_cw(&mut self) {
        self.turn(1);
    }

    pub fn rotate_ccw(&mut self) {
        self.turn(-1);
    }

    fn turn(&mut self, n: i32) {
        let before = self.rect();
        self.turns = (i32::from(self.turns) + n).rem_euclid(4) as u8;
        if self.mode == Mode::Zoom {
            let after = self.rect();
            self.off_x = before.x + before.w / 2 - after.w / 2;
            self.off_y = before.y + before.h / 2 - after.h / 2;
            self.settle();
        }
    }

    /// The turns the person added, in quarters clockwise, 0 to 3.
    pub const fn turned_quarters(&self) -> u8 {
        self.turns
    }

    /// Writes the clamped position back.
    fn settle(&mut self) {
        let r = self.rect();
        self.off_x = r.x;
        self.off_y = r.y;
    }
}
