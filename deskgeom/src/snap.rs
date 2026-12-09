//! Window snapping (D-6): the zones a window snaps to (halves, quarters, and
//! Windows 11's 50/50, 33/67 and three-column layouts), the rectangle each
//! zone is on a screen, the hot zones along the screen's edges and corners
//! that pick a zone from the pointer, and the Win+arrow keys' steps.
//!
//! Every rectangle comes from the work area of [`Layout::for_screen`] (the
//! screen above the taskbar), cut at whole px: a cut `k` of `n` along a span
//! is `origin + len * k / n` rounded down, and a zone is the span between two
//! cuts, so the zones of one layout meet on the same cut and an odd width
//! leaves no gap and no overlap. [`Zone::Full`] is the layout's `maximized`
//! rectangle, which stays left of the Kai pane when the pane is open at
//! 1280 wide and up; every other zone is a part of the whole work area.
//!
//! A zone is unavailable when its rectangle `is_empty()`: a screen 1 or 2 px
//! wide, or with a work area 1 px high, gives zero-size targets for the zones
//! it cannot split, and a caller does not snap to one. Right-hand zones
//! (`RightHalf`, `TopRight`, the right thirds) are cut from the whole work
//! area, so with the Kai pane open they sit under it; only `Full` keeps
//! clear of it.
//!
//! All numbers are logical px, as in the rest of the crate: a caller at a
//! scale above 1 turns the pointer into logical px first (`scale::to_logical`)
//! and the rectangle into physical px after (`scale::to_physical`). No
//! function here panics for any screen size or point; a screen with no work
//! area has no hot zone and every target is empty.

use crate::{Layout, Point, Rect};

/// How far in from the screen's edge the pointer is on the edge.
pub const HOT_EDGE: i32 = 8;
/// How far along an edge from a corner the pointer still means the corner.
pub const HOT_CORNER: i32 = 64;

/// A place a window can snap to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    /// The whole of the room maximize gives.
    Full,
    LeftHalf,
    RightHalf,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    LeftThird,
    MiddleThird,
    RightThird,
    /// The left two thirds, with the right third beside it (67/33).
    LeftTwoThirds,
    /// The right two thirds, with the left third beside it (33/67).
    RightTwoThirds,
}

impl Zone {
    pub const ALL: [Zone; 12] = [
        Zone::Full,
        Zone::LeftHalf,
        Zone::RightHalf,
        Zone::TopLeft,
        Zone::TopRight,
        Zone::BottomLeft,
        Zone::BottomRight,
        Zone::LeftThird,
        Zone::MiddleThird,
        Zone::RightThird,
        Zone::LeftTwoThirds,
        Zone::RightTwoThirds,
    ];

    /// The zone's columns and rows: each is `(from, to, of)`, the cuts `from`
    /// and `to` of `of` equal parts.
    const fn cells(self) -> ((i32, i32, i32), (i32, i32, i32)) {
        const ALL: (i32, i32, i32) = (0, 1, 1);
        match self {
            Zone::Full => (ALL, ALL),
            Zone::LeftHalf => ((0, 1, 2), ALL),
            Zone::RightHalf => ((1, 2, 2), ALL),
            Zone::TopLeft => ((0, 1, 2), (0, 1, 2)),
            Zone::TopRight => ((1, 2, 2), (0, 1, 2)),
            Zone::BottomLeft => ((0, 1, 2), (1, 2, 2)),
            Zone::BottomRight => ((1, 2, 2), (1, 2, 2)),
            Zone::LeftThird => ((0, 1, 3), ALL),
            Zone::MiddleThird => ((1, 2, 3), ALL),
            Zone::RightThird => ((2, 3, 3), ALL),
            Zone::LeftTwoThirds => ((0, 2, 3), ALL),
            Zone::RightTwoThirds => ((1, 3, 3), ALL),
        }
    }
}

/// One of Windows 11's snap layouts: the zones that tile the work area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    /// 50/50.
    Halves,
    /// 33/67.
    OneTwo,
    /// 67/33.
    TwoOne,
    /// Three equal columns.
    Columns,
    /// 2 by 2.
    Quarters,
}

impl Preset {
    pub const ALL: [Preset; 5] = [
        Preset::Halves,
        Preset::OneTwo,
        Preset::TwoOne,
        Preset::Columns,
        Preset::Quarters,
    ];

    /// The layout's zones, left to right and top to bottom.
    pub const fn zones(self) -> &'static [Zone] {
        match self {
            Preset::Halves => &[Zone::LeftHalf, Zone::RightHalf],
            Preset::OneTwo => &[Zone::LeftThird, Zone::RightTwoThirds],
            Preset::TwoOne => &[Zone::LeftTwoThirds, Zone::RightThird],
            Preset::Columns => &[Zone::LeftThird, Zone::MiddleThird, Zone::RightThird],
            Preset::Quarters => &[
                Zone::TopLeft,
                Zone::TopRight,
                Zone::BottomLeft,
                Zone::BottomRight,
            ],
        }
    }
}

/// The cut `k` of `n` along the span `[from, from + len)`.
const fn cut(from: i32, len: i32, k: i32, n: i32) -> i32 {
    from + (len as i64 * k as i64 / n as i64) as i32
}

/// The rectangle `zone` is on `layout`'s screen: empty (and never negative)
/// when the screen has no work area.
pub const fn target(layout: &Layout, zone: Zone) -> Rect {
    let area = match zone {
        Zone::Full => layout.maximized,
        _ => layout.work_area,
    };
    if area.is_empty() {
        return Rect::new(area.x, area.y, 0, 0);
    }
    let ((c0, c1, cn), (r0, r1, rn)) = zone.cells();
    let (x0, x1) = (cut(area.x, area.w, c0, cn), cut(area.x, area.w, c1, cn));
    let (y0, y1) = (cut(area.y, area.h, r0, rn), cut(area.y, area.h, r1, rn));
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

/// `p` pulled inside the screen: at a fractional scale the last physical
/// column or row converts to one past the logical screen's (2559 at 3.0 is
/// 853 on an 853 px screen), so a caller clamps a converted pointer before
/// [`hot_zone`], which reads a point off the screen as asking for nothing.
/// It is for points converted from a pointer that is on the physical screen;
/// a point that was off the screen to begin with should not be clamped in.
pub const fn clamp_to_screen(layout: &Layout, p: Point) -> Point {
    let mx = if layout.width > 1 {
        layout.width - 1
    } else {
        0
    };
    let my = if layout.height > 1 {
        layout.height - 1
    } else {
        0
    };
    Point {
        x: if p.x < 0 {
            0
        } else if p.x > mx {
            mx
        } else {
            p.x
        },
        y: if p.y < 0 {
            0
        } else if p.y > my {
            my
        } else {
            p.y
        },
    }
}

/// The zone the pointer at `p` asks for, or none: the top edge maximizes, the
/// left and right edges snap a half, and the screen's four corners snap a
/// quarter (within [`HOT_CORNER`] along an edge of the corner; down a side
/// edge the bottom corner is measured from the work area's bottom, so a
/// bottom quarter is 16 px of work area and the 48 px taskbar under it). The bottom
/// edge snaps only at its corners. A point outside the screen, and a screen
/// with no work area, ask for nothing.
pub const fn hot_zone(layout: &Layout, p: Point) -> Option<Zone> {
    let (w, h) = (layout.width, layout.height);
    if layout.work_area.is_empty() || p.x < 0 || p.y < 0 || p.x >= w || p.y >= h {
        return None;
    }
    let left = p.x < HOT_EDGE;
    let right = p.x >= w - HOT_EDGE;
    let top = p.y < HOT_EDGE;
    let bottom = p.y >= h - HOT_EDGE;
    let near_left = p.x < HOT_CORNER;
    let near_right = p.x >= w - HOT_CORNER;
    let near_top = p.y < HOT_CORNER;
    let near_bottom = p.y >= layout.work_area.bottom() - HOT_CORNER;
    if top {
        return Some(if near_left {
            Zone::TopLeft
        } else if near_right {
            Zone::TopRight
        } else {
            Zone::Full
        });
    }
    if bottom {
        return if near_left {
            Some(Zone::BottomLeft)
        } else if near_right {
            Some(Zone::BottomRight)
        } else {
            None
        };
    }
    if left {
        return Some(if near_top {
            Zone::TopLeft
        } else if near_bottom {
            Zone::BottomLeft
        } else {
            Zone::LeftHalf
        });
    }
    if right {
        return Some(if near_top {
            Zone::TopRight
        } else if near_bottom {
            Zone::BottomRight
        } else {
            Zone::RightHalf
        });
    }
    None
}

/// Where a window is: free, in a zone, or minimized.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Floating,
    Zone(Zone),
    Minimized,
}

impl Place {
    /// Every place a window can be.
    pub const ALL: [Place; 14] = [
        Place::Floating,
        Place::Zone(Zone::Full),
        Place::Zone(Zone::LeftHalf),
        Place::Zone(Zone::RightHalf),
        Place::Zone(Zone::TopLeft),
        Place::Zone(Zone::TopRight),
        Place::Zone(Zone::BottomLeft),
        Place::Zone(Zone::BottomRight),
        Place::Zone(Zone::LeftThird),
        Place::Zone(Zone::MiddleThird),
        Place::Zone(Zone::RightThird),
        Place::Zone(Zone::LeftTwoThirds),
        Place::Zone(Zone::RightTwoThirds),
        Place::Minimized,
    ];
}

/// A Win+arrow key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrow {
    Left,
    Right,
    Up,
    Down,
}

/// Where Win+`key` takes a window from `from`, as Windows 11 steps it on one
/// screen: left and right move across (a window in the opposite half or
/// column is let go, and one free snaps to that side), up grows (a half to
/// its quarter's top, a bottom quarter to its half, a free window to full)
/// and down shrinks (full lets go, a half to its bottom quarter, a top
/// quarter to its half, a bottom quarter or a free window minimizes). A
/// minimized window is raised to floating by Up and stays under the others.
///
/// This is a simplification of Windows 11, not a copy. It differs, as far as
/// is known, in: a top quarter's Up (stays here) and Down (to its half here),
/// Left from a right-hand place (a top-right quarter goes to the top-left one
/// and a right half lets go here), the thirds and two-thirds (the arrows walk
/// their columns here, where Windows has no keys for them), and Up on a
/// minimized window (floats here, without remembering where it was).
pub const fn step(from: Place, key: Arrow) -> Place {
    use Arrow::*;
    use Zone::*;
    let zone = match from {
        Place::Minimized => {
            return match key {
                Up => Place::Floating,
                _ => Place::Minimized,
            };
        }
        Place::Floating => {
            return match key {
                Left => Place::Zone(LeftHalf),
                Right => Place::Zone(RightHalf),
                Up => Place::Zone(Full),
                Down => Place::Minimized,
            };
        }
        Place::Zone(z) => z,
    };
    let to = match (zone, key) {
        (Full | LeftHalf, Left) => LeftHalf,
        (RightHalf, Left) | (LeftHalf, Right) => return Place::Floating,
        (Full | RightHalf, Right) => RightHalf,
        (Full, Up) => Full,
        (Full, Down) => return Place::Floating,
        (LeftHalf, Up) => TopLeft,
        (RightHalf, Up) => TopRight,
        (LeftHalf, Down) => BottomLeft,
        (RightHalf, Down) => BottomRight,
        (TopLeft | BottomLeft, Left) => zone,
        (TopRight, Left) => TopLeft,
        (BottomRight, Left) => BottomLeft,
        (TopRight | BottomRight, Right) => zone,
        (TopLeft, Right) => TopRight,
        (BottomLeft, Right) => BottomRight,
        (TopLeft | TopRight, Up) => zone,
        (BottomLeft, Up) => LeftHalf,
        (BottomRight, Up) => RightHalf,
        (TopLeft, Down) => LeftHalf,
        (TopRight, Down) => RightHalf,
        (BottomLeft | BottomRight, Down) => return Place::Minimized,
        // The thirds and two-thirds: left and right walk the columns, up
        // grows to full and down lets go.
        (RightThird, Left) => MiddleThird,
        (MiddleThird | LeftThird, Left) => LeftThird,
        (LeftTwoThirds | RightTwoThirds, Left) => LeftTwoThirds,
        (LeftThird, Right) => MiddleThird,
        (MiddleThird | RightThird, Right) => RightThird,
        (LeftTwoThirds | RightTwoThirds, Right) => RightTwoThirds,
        (_, Up) => Full,
        (_, Down) => return Place::Floating,
    };
    Place::Zone(to)
}
