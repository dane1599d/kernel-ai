use crate::snap::*;
use crate::{Layout, Point, Rect, UiState, scale};

fn layout(w: i32, h: i32) -> Layout {
    Layout::for_screen(w, h, UiState::default())
}

fn at(x: i32, y: i32) -> Point {
    Point { x, y }
}

/// Every layout of `preset` tiles the work area exactly: inside it, no two
/// zones overlap, and the areas add up to the whole, so there is no gap.
fn tiles(l: &Layout, preset: Preset) {
    let mut sum = 0;
    let zones = preset.zones();
    for (i, &a) in zones.iter().enumerate() {
        let ra = target(l, a);
        assert!(ra.x >= l.work_area.x && ra.right() <= l.work_area.right());
        assert!(ra.y >= l.work_area.y && ra.bottom() <= l.work_area.bottom());
        if l.work_area.w >= 3 && l.work_area.h >= 2 {
            assert!(
                !ra.is_empty(),
                "{preset:?} {a:?} on {}x{}",
                l.width,
                l.height
            );
        }
        sum += ra.area();
        for &b in &zones[i + 1..] {
            assert_eq!(ra.intersect(&target(l, b)), None, "{preset:?} {a:?} {b:?}");
        }
    }
    assert_eq!(
        sum,
        l.work_area.area(),
        "{preset:?} on {}x{}",
        l.width,
        l.height
    );
}

#[test]
fn every_layout_tiles_every_small_screen_to_the_pixel() {
    // Widths 4 to 300 and heights 52 to 130 (4 to 82 px of work area) take in
    // every remainder of a split by 2 and by 3, odd widths among them. Under 3
    // px a column is empty, which is the zone's own business.
    for w in 4..=300 {
        for h in 52..=130 {
            let l = layout(w, h);
            for p in Preset::ALL {
                tiles(&l, p);
            }
        }
    }
}

#[test]
fn the_odd_widths_split_the_extra_pixel_one_way() {
    let l = layout(1279, 800);
    assert_eq!(target(&l, Zone::LeftHalf), Rect::new(0, 0, 639, 752));
    assert_eq!(target(&l, Zone::RightHalf), Rect::new(639, 0, 640, 752));
    assert_eq!(target(&l, Zone::LeftThird), Rect::new(0, 0, 426, 752));
    assert_eq!(target(&l, Zone::MiddleThird), Rect::new(426, 0, 426, 752));
    assert_eq!(target(&l, Zone::RightThird), Rect::new(852, 0, 427, 752));
    assert_eq!(target(&l, Zone::LeftTwoThirds), Rect::new(0, 0, 852, 752));
    assert_eq!(
        target(&l, Zone::RightTwoThirds),
        Rect::new(426, 0, 853, 752)
    );
    let l = layout(1280, 801);
    assert_eq!(target(&l, Zone::TopLeft), Rect::new(0, 0, 640, 376));
    assert_eq!(target(&l, Zone::BottomLeft), Rect::new(0, 376, 640, 377));
}

#[test]
fn the_screens_from_one_pixel_to_8k_never_panic_and_tile() {
    let sizes = [
        (1, 1),
        (1, 48),
        (1, 49),
        (48, 48),
        (49, 49),
        (640, 480),
        (1024, 768),
        (1279, 799),
        (1920, 1080),
        (3840, 2160),
        (7680, 4320),
        (i32::MAX, i32::MAX),
    ];
    for (w, h) in sizes {
        let l = layout(w, h);
        for z in Zone::ALL {
            let r = target(&l, z);
            assert!(r.w >= 0 && r.h >= 0, "{z:?} on {w}x{h}");
        }
        if l.work_area.is_empty() {
            for z in Zone::ALL {
                assert!(target(&l, z).is_empty(), "{z:?} on {w}x{h}");
            }
        } else {
            for p in Preset::ALL {
                tiles(&l, p);
            }
        }
    }
}

#[test]
fn every_scale_tiles_its_logical_screen() {
    // The screens of the scale tests, at every physical width from none known
    // to a 4 m wall, so every step of the scale from 1.0 to 3.0 is met.
    let mut seen = [false; 3];
    for (pw, ph) in [(1920, 1080), (2560, 1440), (3840, 2160), (7680, 4320)] {
        for mm in [0, 60, 120, 200, 300, 450, 600, 800, 1200, 1600, 4000] {
            let s = scale::for_screen(pw as u32, mm);
            assert!((scale::ONE..=360).contains(&s));
            seen[match s {
                120 => 0,
                360 => 2,
                _ => 1,
            }] = true;
            let (w, h) = scale::logical_size(pw, ph, mm);
            let l = layout(w, h);
            for p in Preset::ALL {
                tiles(&l, p);
            }
            // The corners of the physical pointer's reach land in the same
            // zones in logical px.
            let px = |x, y| {
                hot_zone(
                    &l,
                    clamp_to_screen(&l, at(scale::to_logical(x, s), scale::to_logical(y, s))),
                )
            };
            assert_eq!(px(0, 0), Some(Zone::TopLeft), "{pw}x{ph} {mm}mm");
            assert_eq!(
                px(pw - 1, 0),
                Some(Zone::TopRight),
                "{pw}x{ph} {mm}mm s{s} {w}x{h}"
            );
            assert_eq!(px(0, ph - 1), Some(Zone::BottomLeft));
            assert_eq!(px(pw - 1, ph - 1), Some(Zone::BottomRight));
        }
    }
    assert_eq!(seen, [true; 3]);
}

#[test]
fn full_stays_left_of_the_pane_the_others_do_not() {
    let l = Layout::for_screen(1920, 1080, UiState { pane_open: true });
    assert_eq!(target(&l, Zone::Full), l.maximized);
    assert!(l.maximized.w < l.work_area.w);
    assert_eq!(target(&l, Zone::RightHalf).right(), 1920);
}

#[test]
fn the_edges_and_corners_pick_their_zones() {
    let l = layout(1280, 800);
    let z = |x, y| hot_zone(&l, at(x, y));
    assert_eq!(z(640, 0), Some(Zone::Full));
    assert_eq!(z(0, 400), Some(Zone::LeftHalf));
    assert_eq!(z(1279, 400), Some(Zone::RightHalf));
    assert_eq!(z(0, 0), Some(Zone::TopLeft));
    assert_eq!(z(1279, 0), Some(Zone::TopRight));
    assert_eq!(z(0, 799), Some(Zone::BottomLeft));
    assert_eq!(z(1279, 799), Some(Zone::BottomRight));
    // Along the left edge, 64 from a corner is still the corner; 64 further in
    // is the half. The same along the top and the bottom.
    assert_eq!(z(0, HOT_CORNER - 1), Some(Zone::TopLeft));
    assert_eq!(z(0, HOT_CORNER), Some(Zone::LeftHalf));
    // The bottom corner is measured from the work area's bottom (752): 16 px
    // of work area and the 48 px taskbar.
    let work_bottom = l.work_area.bottom();
    assert_eq!(z(0, work_bottom - HOT_CORNER), Some(Zone::BottomLeft));
    assert_eq!(z(0, work_bottom - HOT_CORNER - 1), Some(Zone::LeftHalf));
    assert_eq!(z(0, 799), Some(Zone::BottomLeft));
    assert_eq!(z(1279, work_bottom - HOT_CORNER), Some(Zone::BottomRight));
    assert_eq!(z(1279, work_bottom - HOT_CORNER - 1), Some(Zone::RightHalf));
    assert_eq!(z(HOT_CORNER - 1, 0), Some(Zone::TopLeft));
    assert_eq!(z(HOT_CORNER, 0), Some(Zone::Full));
    assert_eq!(z(1279 - HOT_CORNER + 1, 799), Some(Zone::BottomRight));
    assert_eq!(z(1279 - HOT_CORNER, 799), None);
    // The band is HOT_EDGE wide.
    assert_eq!(z(HOT_EDGE - 1, 400), Some(Zone::LeftHalf));
    assert_eq!(z(HOT_EDGE, 400), None);
    assert_eq!(z(1279 - HOT_EDGE + 1, 400), Some(Zone::RightHalf));
    assert_eq!(z(1279 - HOT_EDGE, 400), None);
    assert_eq!(z(640, HOT_EDGE - 1), Some(Zone::Full));
    assert_eq!(z(640, HOT_EDGE), None);
    assert_eq!(z(640, 400), None);
    assert_eq!(
        z(640, 799),
        None,
        "the bottom edge snaps at its corners only"
    );
}

#[test]
fn a_point_off_the_screen_asks_for_nothing() {
    let l = layout(1280, 800);
    for (x, y) in [
        (-1, 0),
        (0, -1),
        (1280, 0),
        (0, 800),
        (1280, 800),
        (-1, -1),
        (i32::MIN, i32::MIN),
        (i32::MAX, i32::MAX),
        (i32::MIN, 400),
        (400, i32::MAX),
    ] {
        assert_eq!(hot_zone(&l, at(x, y)), None, "{x},{y}");
    }
}

#[test]
fn the_clamp_pulls_a_point_inside_and_leaves_one_inside_alone() {
    let l = layout(853, 480);
    assert_eq!(clamp_to_screen(&l, at(853, 480)), at(852, 479));
    assert_eq!(clamp_to_screen(&l, at(-4, i32::MAX)), at(0, 479));
    assert_eq!(clamp_to_screen(&l, at(300, 200)), at(300, 200));
    assert_eq!(clamp_to_screen(&layout(0, 0), at(5, 5)), at(0, 0));
    assert_eq!(
        hot_zone(&l, clamp_to_screen(&l, at(853, 0))),
        Some(Zone::TopRight)
    );
}

#[test]
fn a_screen_with_no_work_area_has_no_hot_zone() {
    for (w, h) in [(1, 1), (100, 48), (100, 0), (0, 0), (-5, -5), (100, -3)] {
        let l = layout(w, h);
        for (x, y) in [(0, 0), (w - 1, h - 1), (0, h / 2), (w / 2, 0)] {
            assert_eq!(hot_zone(&l, at(x, y)), None, "{w}x{h} {x},{y}");
        }
        for z in Zone::ALL {
            assert!(target(&l, z).is_empty());
        }
    }
}

#[test]
fn every_pixel_of_a_small_screen_has_a_zone_with_room() {
    // 200x150: every point is read; a hot point's zone is not empty, and only
    // the bands along the edges ask for anything.
    let l = layout(200, 150);
    for y in 0..150 {
        for x in 0..200 {
            let on_band = !(HOT_EDGE..200 - HOT_EDGE).contains(&x)
                || !(HOT_EDGE..150 - HOT_EDGE).contains(&y);
            match hot_zone(&l, at(x, y)) {
                Some(z) => {
                    assert!(on_band, "{x},{y}");
                    assert!(!target(&l, z).is_empty());
                }
                None => assert!(!on_band || y >= 150 - HOT_EDGE, "{x},{y}"),
            }
        }
    }
}

#[test]
fn win_arrows_step_as_windows_does() {
    use Arrow::*;
    use Place::{Floating, Minimized, Zone as Z};
    let cases = [
        (Floating, Left, Z(Zone::LeftHalf)),
        (Floating, Right, Z(Zone::RightHalf)),
        (Floating, Up, Z(Zone::Full)),
        (Floating, Down, Minimized),
        (Z(Zone::Full), Left, Z(Zone::LeftHalf)),
        (Z(Zone::Full), Right, Z(Zone::RightHalf)),
        (Z(Zone::Full), Up, Z(Zone::Full)),
        (Z(Zone::Full), Down, Floating),
        (Z(Zone::LeftHalf), Left, Z(Zone::LeftHalf)),
        (Z(Zone::LeftHalf), Right, Floating),
        (Z(Zone::LeftHalf), Up, Z(Zone::TopLeft)),
        (Z(Zone::LeftHalf), Down, Z(Zone::BottomLeft)),
        (Z(Zone::RightHalf), Left, Floating),
        (Z(Zone::RightHalf), Right, Z(Zone::RightHalf)),
        (Z(Zone::RightHalf), Up, Z(Zone::TopRight)),
        (Z(Zone::RightHalf), Down, Z(Zone::BottomRight)),
        (Z(Zone::TopLeft), Right, Z(Zone::TopRight)),
        (Z(Zone::TopLeft), Left, Z(Zone::TopLeft)),
        (Z(Zone::TopLeft), Up, Z(Zone::TopLeft)),
        (Z(Zone::TopLeft), Down, Z(Zone::LeftHalf)),
        (Z(Zone::TopRight), Left, Z(Zone::TopLeft)),
        (Z(Zone::TopRight), Down, Z(Zone::RightHalf)),
        (Z(Zone::BottomLeft), Right, Z(Zone::BottomRight)),
        (Z(Zone::BottomLeft), Up, Z(Zone::LeftHalf)),
        (Z(Zone::BottomLeft), Down, Minimized),
        (Z(Zone::BottomRight), Left, Z(Zone::BottomLeft)),
        (Z(Zone::BottomRight), Up, Z(Zone::RightHalf)),
        (Z(Zone::BottomRight), Down, Minimized),
        (Minimized, Up, Floating),
        (Minimized, Left, Minimized),
        (Minimized, Right, Minimized),
        (Minimized, Down, Minimized),
        (Z(Zone::LeftThird), Right, Z(Zone::MiddleThird)),
        (Z(Zone::MiddleThird), Right, Z(Zone::RightThird)),
        (Z(Zone::MiddleThird), Left, Z(Zone::LeftThird)),
        (Z(Zone::RightThird), Left, Z(Zone::MiddleThird)),
        (Z(Zone::RightTwoThirds), Left, Z(Zone::LeftTwoThirds)),
        (Z(Zone::LeftTwoThirds), Right, Z(Zone::RightTwoThirds)),
        (Z(Zone::MiddleThird), Up, Z(Zone::Full)),
        (Z(Zone::MiddleThird), Down, Floating),
    ];
    for (from, key, to) in cases {
        assert_eq!(step(from, key), to, "{from:?} {key:?}");
    }
}

#[test]
fn win_arrows_from_every_state_end_somewhere_in_a_few_steps() {
    // Every state and every key gives a place, and a key held down settles:
    // Up and Down in three steps, Left and Right in three (a half passes
    // through floating on the way to the other side, and stays on its own).
    for from in Place::ALL {
        for key in [Arrow::Left, Arrow::Right, Arrow::Up, Arrow::Down] {
            let mut p = from;
            let mut settled = false;
            for _ in 0..4 {
                let n = step(p, key);
                if n == p {
                    settled = true;
                    break;
                }
                p = n;
            }
            if matches!(key, Arrow::Left | Arrow::Right) {
                assert!(settled, "{from:?} {key:?} never settles, at {p:?}");
            }
            // Whatever it is, it is one of the places.
            assert!(Place::ALL.contains(&p));
        }
    }
}

#[test]
fn a_zone_is_the_same_rectangle_however_a_window_got_there() {
    // A step's zone has a target on any screen the keyboard reaches.
    let l = layout(1366, 768);
    for from in Place::ALL {
        for key in [Arrow::Left, Arrow::Right, Arrow::Up, Arrow::Down] {
            if let Place::Zone(z) = step(from, key) {
                assert!(!target(&l, z).is_empty());
            }
        }
    }
}
