use crate::screens::{Error, MAX_SCREENS, Pointer, Screens, Spec, valid};
use crate::{Point, Rect, TASKBAR, scale};
use core::ops::Range;

pub(crate) fn spec(id: u32, w: u32, h: u32, mm: u32, x: i32, y: i32) -> Spec {
    Spec {
        id,
        width: w,
        height: h,
        width_mm: mm,
        at: Point { x, y },
    }
}

/// 1920 x 1080 at 1.0, and the same size at 3.0 (5760 x 3240 over 508 mm).
pub(crate) fn hd(id: u32, x: i32, y: i32) -> Spec {
    spec(id, 1920, 1080, 0, x, y)
}
pub(crate) fn big(id: u32, x: i32, y: i32) -> Spec {
    spec(id, 5760, 3240, 508, x, y)
}

fn ok(s: &Screens) {
    assert!(valid(s.screens()), "{:?}", s.screens());
    for a in s.screens() {
        assert!(a.rect.w >= 1 && a.rect.h >= 1);
    }
}

#[test]
fn a_valid_arrangement_is_left_as_it_is() {
    let s = Screens::new(&[hd(1, 0, 0), spec(2, 2560, 1440, 0, 1920, 100)], 1).unwrap();
    assert!(!s.snapped());
    // 2560 wide is 1.25: 2048 x 1152 logical.
    assert_eq!(s.get(2).unwrap().scale, 150);
    assert_eq!(s.get(2).unwrap().rect, Rect::new(1920, 100, 2048, 1152));
    // Listed the other way round, or with the primary second, the same.
    let t = Screens::new(&[spec(2, 2560, 1440, 0, 1920, 100), hd(1, 0, 0)], 1).unwrap();
    assert!(!t.snapped());
    assert_eq!(t.primary().id, 1);
    ok(&t);
}

#[test]
fn a_gap_an_overlap_and_a_corner_touch_are_snapped() {
    for (x, y) in [
        (2000, 0),
        (1000, 0),
        (1920, 1080),
        (1920, -1080),
        (-5, -5),
        (0, 0),
    ] {
        let s = Screens::new(&[hd(1, 0, 0), hd(2, x, y)], 1).unwrap();
        assert!(s.snapped(), "{x} {y}");
        ok(&s);
        // The primary stays where it was put.
        assert_eq!(s.get(1).unwrap().rect, Rect::new(0, 0, 1920, 1080));
    }
    // The gap closes toward where it was wanted: right of, a little low.
    let s = Screens::new(&[hd(1, 0, 0), hd(2, 2000, 40)], 1).unwrap();
    assert_eq!(s.get(2).unwrap().rect, Rect::new(1920, 40, 1920, 1080));
    // A corner touch is moved to share an edge, the nearest one.
    let s = Screens::new(&[hd(1, 0, 0), hd(2, 1920, 1080)], 1).unwrap();
    let r = s.get(2).unwrap().rect;
    assert!(r == Rect::new(1920, 1079, 1920, 1080) || r == Rect::new(1919, 1080, 1920, 1080));
}

#[test]
fn a_screen_may_be_at_a_negative_or_huge_offset() {
    let s = Screens::new(&[hd(1, 0, 0), hd(2, -1920, 0)], 1).unwrap();
    assert!(!s.snapped());
    for (x, y) in [
        (i32::MIN, i32::MIN),
        (i32::MAX, i32::MAX),
        (i32::MIN, i32::MAX),
        (-100_000, 7),
        (1 << 30, 0),
    ] {
        let s = Screens::new(&[hd(1, 0, 0), hd(2, x, y), hd(3, y, x)], 1).unwrap();
        ok(&s);
        for sc in s.screens() {
            assert!(sc.rect.x.unsigned_abs() < 1 << 26 && sc.rect.y.unsigned_abs() < 1 << 26);
        }
    }
    // The primary at an extreme is cut, not wrapped.
    let s = Screens::new(&[hd(1, i32::MAX, i32::MIN), hd(2, 0, 0)], 1).unwrap();
    ok(&s);
}

#[test]
fn eight_big_screens_at_the_corner_of_the_range_do_not_overflow() {
    let all: [Spec; 8] =
        core::array::from_fn(|i| spec(i as u32, 16_384, 16_384, 0, i32::MAX, i32::MAX));
    ok(&Screens::new(&all, 0).unwrap());
    let all: [Spec; 8] =
        core::array::from_fn(|i| spec(i as u32, 16_384, 16_384, 0, i32::MIN, i32::MIN));
    ok(&Screens::new(&all, 7).unwrap());
}

#[test]
fn a_position_cut_to_the_range_counts_as_snapped() {
    const R: i32 = 1 << 24;
    // One screen is always valid, so only the cut can move it.
    for (x, y) in [(i32::MAX, 0), (0, i32::MIN), (R + 1, -R - 1)] {
        let s = Screens::new(&[hd(1, x, y)], 1).unwrap();
        assert!(s.snapped(), "{x} {y}");
        assert_eq!(
            s.primary().rect,
            Rect::new(x.clamp(-R, R), y.clamp(-R, R), 1920, 1080)
        );
    }
    // At the end of the range it is not cut, and stays where it was put.
    let s = Screens::new(&[hd(1, R, -R), hd(2, R - 1920, -R)], 1).unwrap();
    assert!(!s.snapped());
    assert_eq!(s.get(1).unwrap().rect, Rect::new(R, -R, 1920, 1080));
    assert_eq!(s.get(2).unwrap().rect, Rect::new(R - 1920, -R, 1920, 1080));
    // A cut to any screen counts, not only to the last one listed: the first
    // is cut, the second is not, and the two are then valid.
    let s = Screens::new(&[hd(1, R + 5, 0), hd(2, R - 1920, 0)], 1).unwrap();
    assert!(s.snapped());
    assert_eq!(s.get(1).unwrap().rect, Rect::new(R, 0, 1920, 1080));
    assert_eq!(s.get(2).unwrap().rect, Rect::new(R - 1920, 0, 1920, 1080));
}

#[test]
fn the_list_and_the_ids_are_checked() {
    assert_eq!(Screens::new(&[], 1).err(), Some(Error::Empty));
    let nine: [Spec; 9] = core::array::from_fn(|i| hd(i as u32, i as i32 * 1920, 0));
    assert_eq!(Screens::new(&nine, 0).err(), Some(Error::TooMany));
    assert!(Screens::new(&nine[..MAX_SCREENS], 0).is_ok());
    assert_eq!(
        Screens::new(&[hd(1, 0, 0), hd(1, 1920, 0)], 1).err(),
        Some(Error::Duplicate)
    );
    assert_eq!(Screens::new(&[hd(1, 0, 0)], 2).err(), Some(Error::Unknown));
    for (w, h) in [
        (0, 1080),
        (1920, 0),
        (16_385, 10),
        (10, 16_385),
        (u32::MAX, 1),
    ] {
        assert_eq!(
            Screens::new(&[spec(1, w, h, 0, 0, 0)], 1).err(),
            Some(Error::Size),
            "{w}x{h}"
        );
    }
}

#[test]
fn mixed_scales_sit_side_by_side_in_logical_px() {
    let s = Screens::new(&[hd(1, 0, 0), big(2, 1920, 0)], 1).unwrap();
    assert!(!s.snapped());
    assert_eq!(s.get(1).unwrap().scale, 120);
    assert_eq!(s.get(2).unwrap().scale, scale::ONE * 3);
    assert_eq!(s.get(2).unwrap().rect, Rect::new(1920, 0, 1920, 1080));
}

#[test]
fn the_pointer_crosses_every_row_of_a_shared_edge_both_ways() {
    let s = Screens::new(&[hd(1, 0, 0), big(2, 1920, 0)], 1).unwrap();
    // Right across the edge of the 1.0 screen: every row lands on the 3.0 one.
    for y in 0..1080 {
        let p = Pointer {
            screen: 1,
            x: 1919,
            y,
        };
        let q = s.move_by(p, 1, 0);
        assert_eq!((q.screen, q.x), (2, 0), "row {y}");
        assert_eq!(q.y, y * 3, "row {y}");
    }
    // And back: every physical row of the 3.0 screen lands on the 1.0 one.
    for y in 0..3240 {
        let p = Pointer { screen: 2, x: 0, y };
        let q = s.move_by(p, -1, 0);
        assert_eq!((q.screen, q.x), (1, 1919), "row {y}");
        assert_eq!(q.y, y / 3, "row {y}");
    }
    // A step of one px at 3.0 moves it; none is lost to rounding.
    let mut p = Pointer {
        screen: 2,
        x: 100,
        y: 100,
    };
    for _ in 0..10 {
        p = s.move_by(p, 1, 0);
    }
    assert_eq!(p.x, 110);
}

#[test]
fn a_shorter_neighbour_takes_the_rows_it_has_and_clamps_the_rest() {
    // 1920 x 1080 beside 1920 x 540: rows 540 and below have no neighbour.
    let s = Screens::new(&[hd(1, 0, 0), spec(2, 1920, 540, 0, 1920, 0)], 1).unwrap();
    assert!(!s.snapped());
    let q = s.move_by(
        Pointer {
            screen: 1,
            x: 1919,
            y: 100,
        },
        1,
        0,
    );
    assert_eq!((q.screen, q.x, q.y), (2, 0, 100));
    // Past the neighbour's last row it stops at its own edge, 1919.
    let q = s.move_by(
        Pointer {
            screen: 1,
            x: 1919,
            y: 800,
        },
        1,
        0,
    );
    assert_eq!((q.screen, q.x, q.y), (1, 1919, 800));
    // Off the end of everything stops at the edge.
    let q = s.move_by(
        Pointer {
            screen: 2,
            x: 1919,
            y: 5,
        },
        500,
        -500,
    );
    assert_eq!((q.screen, q.x, q.y), (2, 1919, 0));
    let q = s.move_by(
        Pointer {
            screen: 1,
            x: 0,
            y: 0,
        },
        i32::MIN,
        i32::MIN,
    );
    assert_eq!((q.screen, q.x, q.y), (1, 0, 0));
    let q = s.move_by(
        Pointer {
            screen: 1,
            x: 5,
            y: 5,
        },
        i32::MAX,
        i32::MAX,
    );
    // The point it would reach is on no screen, and the way there leaves
    // screen 1 by its bottom edge, which no screen shares: it stops in screen
    // 1's corner, not on screen 2, the nearest.
    assert_eq!((q.screen, q.x, q.y), (1, 1919, 1079));
}

#[test]
fn a_pointer_maps_to_the_shared_space_and_back() {
    let s = Screens::new(&[hd(1, 0, 0), big(2, 1920, 0)], 1).unwrap();
    for (p, sc) in [(Point { x: 5, y: 5 }, 1), (Point { x: 3000, y: 1000 }, 2)] {
        let ptr = s.pointer_at(p).unwrap();
        assert_eq!(ptr.screen, sc);
        assert_eq!(s.shared(ptr), Some(p));
    }
    assert_eq!(s.pointer_at(Point { x: -1, y: 0 }), None);
    assert_eq!(s.pointer_at(Point { x: 3840, y: 0 }), None);
    assert_eq!(
        s.shared(Pointer {
            screen: 9,
            x: 0,
            y: 0
        }),
        None
    );
}

/// Screen 1 is 1920 x 1080 at (0, 0) and `other` is screen 2, sharing part of
/// one of its edges.
pub(crate) fn two(other: Spec) -> Screens {
    let s = Screens::new(&[hd(1, 0, 0), other], 1).unwrap();
    assert!(!s.snapped());
    s
}

/// For each place `i` along an edge of screen 1, a pointer at `at(i)` moved
/// out by `by(k)` and `j` px along the edge, with `|j| < k`, leaves by that
/// edge at `i`. Where `i` is in `shared` it lands on screen 2 at
/// `lands(i + j, k)`, cut to screen 2 when thrown past it (k = 5000); else it
/// stays on its own edge, slid along it to `at(i + j)`, cut to that edge.
fn edge(
    s: &Screens,
    along: i32,
    shared: Range<i32>,
    at: impl Fn(i32) -> (i32, i32),
    by: impl Fn(i32) -> (i32, i32),
    lands: impl Fn(i32, i32) -> (i32, i32),
) {
    let o = s.get(2).unwrap();
    let ((x0, y0), (x1, y1)) = (at(0), at(1));
    for i in 0..along {
        let (x, y) = at(i);
        for k in [1, 10, 500, 5000] {
            for j in [0, k - 1, 1 - k] {
                let (dx, dy) = by(k);
                let (dx, dy) = (dx + j * (x1 - x0), dy + j * (y1 - y0));
                let q = s.move_by(Pointer { screen: 1, x, y }, dx, dy);
                let want = if shared.contains(&i) {
                    let (x, y) = lands(i + j, k);
                    (
                        2,
                        x.clamp(0, o.width as i32 - 1),
                        y.clamp(0, o.height as i32 - 1),
                    )
                } else {
                    let (x, y) = at((i + j).clamp(0, along - 1));
                    (1, x, y)
                };
                assert_eq!((q.screen, q.x, q.y), want, "at {i} by {k} along {j}");
            }
        }
    }
}

#[test]
fn the_pointer_stops_at_an_edge_row_the_screens_do_not_share() {
    // 1920 x 540 right of 1920 x 1080: row 545 has no neighbour, so 10 px
    // right from 1919 stays at 1919, though screen 2 is the nearer.
    let s = two(spec(2, 1920, 540, 0, 1920, 0));
    let q = s.move_by(
        Pointer {
            screen: 1,
            x: 1919,
            y: 545,
        },
        10,
        0,
    );
    assert_eq!((q.screen, q.x, q.y), (1, 1919, 545));
    // At the corner row 539 crosses and row 540 does not, by 1, 10 or 500 px.
    for (y, to) in [(539, 2), (540, 1)] {
        for k in [1, 10, 500] {
            let q = s.move_by(
                Pointer {
                    screen: 1,
                    x: 1919,
                    y,
                },
                k,
                0,
            );
            assert_eq!(q.screen, to, "row {y} by {k}");
        }
    }
    // Every row of that edge, and of the left, bottom and top edges with the
    // neighbour likewise on half of it.
    edge(
        &s,
        1080,
        0..540,
        |y| (1919, y),
        |k| (k, 0),
        |y, k| (k - 1, y),
    );
    let s = two(spec(2, 1920, 540, 0, -1920, 0));
    edge(
        &s,
        1080,
        0..540,
        |y| (0, y),
        |k| (-k, 0),
        |y, k| (1920 - k, y),
    );
    let s = two(spec(2, 960, 1080, 0, 0, 1080));
    edge(
        &s,
        1920,
        0..960,
        |x| (x, 1079),
        |k| (0, k),
        |x, k| (x, k - 1),
    );
    let s = two(spec(2, 960, 1080, 0, 0, -1080));
    edge(
        &s,
        1920,
        0..960,
        |x| (x, 0),
        |k| (0, -k),
        |x, k| (x, 1080 - k),
    );
    // A neighbour in the middle of the edge: a corner at each end.
    let s = two(spec(2, 1920, 540, 0, 1920, 270));
    edge(
        &s,
        1080,
        270..810,
        |y| (1919, y),
        |k| (k, 0),
        |y, k| (k - 1, y - 270),
    );
}

#[test]
fn entering_from_the_right_or_below_lands_on_the_last_physical_px() {
    // A 1.0 screen right of a 3.0 one: one px left lands on the 3.0 one's last
    // physical column, so one px right crosses back.
    let s = Screens::new(&[big(1, 0, 0), hd(2, 1920, 0)], 1).unwrap();
    assert!(!s.snapped());
    for y in 0..1080 {
        let q = s.move_by(Pointer { screen: 2, x: 0, y }, -1, 0);
        assert_eq!((q.screen, q.x, q.y), (1, 5759, y * 3), "row {y}");
        let b = s.move_by(q, 1, 0);
        assert_eq!((b.screen, b.x, b.y), (2, 0, y), "row {y}");
    }
    // A 1.0 screen below a 3.0 one: its last physical row, and back.
    let s = Screens::new(&[big(1, 0, 0), hd(2, 0, 1080)], 1).unwrap();
    assert!(!s.snapped());
    for x in 0..1920 {
        let q = s.move_by(Pointer { screen: 2, x, y: 0 }, 0, -1);
        assert_eq!((q.screen, q.x, q.y), (1, x * 3, 3239), "column {x}");
        let b = s.move_by(q, 0, 1);
        assert_eq!((b.screen, b.x, b.y), (2, x, 0), "column {x}");
    }
}

#[test]
fn the_physical_px_past_the_last_logical_px_at_one_and_a_half_stay_on_their_screen() {
    // 2560 x 1600 over 452 mm is 1.5, so 1706 x 1066 logical: physical column
    // 2559 and row 1599 are past the last whole logical px (2559 / 1.5 =
    // 1706). Screen 2 is right of it and screen 3 below.
    let s = Screens::new(
        &[
            spec(1, 2560, 1600, 452, 0, 0),
            hd(2, 1706, 0),
            spec(3, 1700, 900, 0, 0, 1066),
        ],
        1,
    )
    .unwrap();
    assert!(!s.snapped());
    assert_eq!(s.get(1).unwrap().scale, 180);
    assert_eq!(s.get(1).unwrap().rect, Rect::new(0, 0, 1706, 1066));
    // They belong to the last logical px, not to the neighbour.
    assert_eq!(
        s.shared(Pointer {
            screen: 1,
            x: 2559,
            y: 1599
        }),
        Some(Point { x: 1705, y: 1065 })
    );
    let back = |x, y| {
        let at = s.shared(Pointer { screen: 1, x, y }).unwrap();
        s.pointer_at(at).map(|q| q.screen)
    };
    for x in 0..2560 {
        for y in [0, 800, 1598, 1599] {
            assert_eq!(back(x, y), Some(1), "{x} {y}");
        }
    }
    for y in 0..1600 {
        for x in [0, 1280, 2558, 2559] {
            assert_eq!(back(x, y), Some(1), "{x} {y}");
        }
    }
    // Entering from screen 2 lands on column 2559, from screen 3 on row 1599,
    // and one px back crosses again. Along the edge it is on the first
    // physical px of the same logical px, ceil(1.5 v), so it comes back to the
    // row or column it left.
    for y in 0..1066 {
        let q = s.move_by(Pointer { screen: 2, x: 0, y }, -1, 0);
        assert_eq!((q.screen, q.x, q.y), (1, 2559, (3 * y + 1) / 2), "row {y}");
        let b = s.move_by(q, 1, 0);
        assert_eq!((b.screen, b.x, b.y), (2, 0, y), "row {y}");
    }
    for x in 0..1700 {
        let q = s.move_by(Pointer { screen: 3, x, y: 0 }, 0, -1);
        assert_eq!(
            (q.screen, q.x, q.y),
            (1, (3 * x + 1) / 2, 1599),
            "column {x}"
        );
        let b = s.move_by(q, 0, 1);
        assert_eq!((b.screen, b.x, b.y), (3, x, 0), "column {x}");
    }
}

#[test]
fn the_taskbar_is_the_primarys_only() {
    let mut s = Screens::new(&[hd(1, 0, 0), hd(2, 1920, 0)], 2).unwrap();
    assert_eq!(s.work_area(), Rect::new(1920, 0, 1920, 1080 - TASKBAR));
    s.set_primary(1).unwrap();
    assert_eq!(s.work_area(), Rect::new(0, 0, 1920, 1080 - TASKBAR));
    assert_eq!(s.set_primary(7), Err(Error::Unknown));
}

#[test]
fn removing_the_primary_makes_the_nearest_one_primary() {
    let mut s = Screens::new(&[hd(1, 0, 0), hd(2, 1920, 0), hd(3, 3840, 0)], 3).unwrap();
    let gone = s.remove(3).unwrap();
    assert_eq!(gone.id, 3);
    assert_eq!(s.primary().id, 2);
    assert!(!s.snapped());
    // A middle one: the others are snapped back together.
    let mut s = Screens::new(&[hd(1, 0, 0), hd(2, 1920, 0), hd(3, 3840, 0)], 1).unwrap();
    s.remove(2).unwrap();
    assert!(s.snapped());
    ok(&s);
    assert_eq!(s.get(3).unwrap().rect, Rect::new(1920, 0, 1920, 1080));
    assert_eq!(s.remove(2), Err(Error::Unknown));
}

#[test]
fn every_screen_but_one_can_go_and_the_last_stays() {
    let mut s = Screens::new(
        &[
            hd(1, 0, 0),
            hd(2, 1920, 0),
            hd(3, 0, 1080),
            hd(4, 1920, 1080),
        ],
        4,
    )
    .unwrap();
    for id in [4, 1, 3] {
        s.remove(id).unwrap();
        ok(&s);
        assert!(s.get(s.primary().id).is_some());
    }
    assert_eq!(s.screens().len(), 1);
    assert_eq!(s.primary().id, 2);
    assert_eq!(s.remove(2), Err(Error::Last));
    assert_eq!(s.screens().len(), 1);
}

#[test]
fn a_window_on_a_gone_screen_goes_to_the_primary_in_the_same_place_clamped() {
    let s = Screens::new(&[hd(1, 0, 0)], 1).unwrap();
    let old = Rect::new(1920, 0, 2560, 1440);
    // Halfway across the old screen is halfway across the primary's work area.
    let w = s.rehome(old, Rect::new(1920 + 1280, 720, 400, 300));
    assert_eq!(w, Rect::new(960, 1032 / 2, 400, 300));
    // The same top-left stays the top-left.
    assert_eq!(
        s.rehome(old, Rect::new(1920, 0, 400, 300)),
        Rect::new(0, 0, 400, 300)
    );
    // Hanging off the old screen, far away, too big: cut to fit and kept inside.
    let w = s.rehome(old, Rect::new(1920 + 100_000, -90_000, 5000, 5000));
    assert_eq!(w, Rect::new(0, 0, 1920, 1080 - TASKBAR));
    let w = s.rehome(old, Rect::new(i32::MIN, i32::MAX, 10, 10));
    assert!(w.x >= 0 && w.y >= 0 && w.right() <= 1920 && w.bottom() <= 1080 - TASKBAR);
    // A window of no size, and an old screen of none.
    let w = s.rehome(Rect::new(0, 0, 0, 0), Rect::new(5, 5, 0, -3));
    assert!(w.w >= 1 && w.h >= 1);
}

/// A small deterministic generator, so a failure is reproducible.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn range(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

#[test]
fn any_arrangement_comes_out_valid_and_keeps_its_sizes_and_the_primary() {
    let mut r = Rng(7);
    for round in 0..3000 {
        let n = 1 + r.range(8) as usize;
        let specs: [Spec; 8] = core::array::from_fn(|i| {
            let big = r.range(4) == 0;
            let at = |r: &mut Rng| match r.range(4) {
                0 => r.range(8000) as i32 - 4000,
                1 => r.next() as i32,
                2 => i32::MIN + r.range(3) as i32,
                _ => i32::MAX - r.range(3) as i32,
            };
            let (x, y) = (at(&mut r), at(&mut r));
            if big {
                spec(
                    i as u32,
                    1 + r.range(16_384) as u32,
                    1 + r.range(16_384) as u32,
                    0,
                    x,
                    y,
                )
            } else {
                spec(
                    i as u32,
                    640 + r.range(3200) as u32,
                    480 + r.range(1800) as u32,
                    r.range(700) as u32,
                    x,
                    y,
                )
            }
        });
        let primary = r.range(n as u64) as u32;
        let mut s = Screens::new(&specs[..n], primary).unwrap();
        ok(&s);
        assert_eq!(s.primary().id, primary, "{round}");
        for sp in &specs[..n] {
            let sc = s.get(sp.id).unwrap();
            assert_eq!((sc.width, sc.height), (sp.width, sp.height));
        }
        // Remove down to one; every step valid, a pointer anywhere stays on a
        // real pixel of a real screen however it is thrown.
        let mut ptr = Pointer {
            screen: s.primary().id,
            x: 0,
            y: 0,
        };
        while s.screens().len() > 1 {
            let id = s.screens()[r.range(s.screens().len() as u64) as usize].id;
            let gone = s.remove(id).unwrap();
            ok(&s);
            let w = s.rehome(
                gone.rect,
                Rect::new(
                    r.next() as i32,
                    r.next() as i32,
                    r.range(9000) as i32,
                    r.range(9000) as i32,
                ),
            );
            let wa = s.work_area();
            assert!(
                w.x >= wa.x && w.y >= wa.y && w.right() <= wa.right() && w.bottom() <= wa.bottom()
            );
            for _ in 0..20 {
                let d = |r: &mut Rng| {
                    if r.range(2) == 0 {
                        r.range(200) as i32 - 100
                    } else {
                        r.next() as i32
                    }
                };
                ptr = s.move_by(ptr, d(&mut r), d(&mut r));
                let sc = s.get(ptr.screen).unwrap();
                assert!(
                    ptr.x >= 0
                        && ptr.y >= 0
                        && (ptr.x as u32) < sc.width
                        && (ptr.y as u32) < sc.height
                );
            }
        }
    }
}
