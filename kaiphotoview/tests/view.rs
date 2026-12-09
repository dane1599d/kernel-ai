//! The view model: fit, zoom, pan, turns.

use kaiphotoview::{KEEP, MAX_ZOOM, MIN_ZOOM, ONE, Orientation, Rect, View};

fn view(win: (u32, u32), img: (u32, u32), exif: u32) -> View {
    let mut v = View::new(win.0, win.1);
    v.open(img.0, img.1, exif);
    v
}

fn r(x: i64, y: i64, w: i64, h: i64) -> Rect {
    Rect { x, y, w, h }
}

/// The image pixel under window point (`px`, `py`), in 1/1000 px.
fn under(v: &View, px: i64, py: i64) -> (i64, i64) {
    let rc = v.rect();
    let z = v.zoom();
    ((px - rc.x) * 1000 * ONE / z, (py - rc.y) * 1000 * ONE / z)
}

#[test]
fn fit_shrinks_to_the_window_and_never_enlarges() {
    let v = view((800, 600), (1600, 1200), 1);
    assert!(v.is_fit());
    assert_eq!(v.zoom(), ONE / 2);
    assert_eq!(v.rect(), r(0, 0, 800, 600));
    // A small image is centred at 100%, not stretched.
    let v = view((800, 600), (100, 50), 1);
    assert_eq!(v.zoom(), ONE);
    assert_eq!(v.rect(), r(350, 275, 100, 50));
    // Wide in a narrow window: the width decides.
    let v = view((400, 600), (1600, 800), 1);
    assert_eq!(v.rect(), r(0, 200, 400, 200));
    // Fit is never over the window by a pixel, on any odd size.
    for w in [1u32, 2, 3, 7, 99, 1023, 4097] {
        for h in [1u32, 5, 100, 777, 65535] {
            let v = view((641, 479), (w, h), 1);
            let rc = v.rect();
            if v.zoom() > MIN_ZOOM {
                assert!(rc.w <= 641 && rc.h <= 479, "{w}x{h} -> {rc:?}");
            }
        }
    }
}

#[test]
fn actual_size_and_steps_of_a_quarter_more() {
    let mut v = view((800, 600), (1600, 1200), 1);
    v.actual_size(None);
    assert!(!v.is_fit());
    assert_eq!(v.zoom(), ONE);
    assert_eq!(v.rect(), r(-400, -300, 1600, 1200), "the middles line up");
    v.zoom_in(None);
    assert_eq!(v.zoom(), 1_250_000);
    v.zoom_in(None);
    assert_eq!(v.zoom(), 1_562_500);
    v.zoom_out(None);
    v.zoom_out(None);
    assert_eq!(v.zoom(), ONE);
    // From fit, a step is 1.25x the fit zoom; a step crossing 100% lands on it.
    let mut v = view((800, 600), (1600, 1200), 1);
    v.zoom_in(None);
    assert_eq!(v.zoom(), 625_000);
    v.zoom_in(None);
    v.zoom_in(None);
    assert_eq!(v.zoom(), 976_563);
    v.zoom_in(None);
    assert_eq!(v.zoom(), ONE, "a step that would cross 100% lands on it");
    let mut v = view((800, 600), (1600, 1200), 1);
    v.actual_size(None);
    v.zoom_out(None);
    assert_eq!(v.zoom(), 800_000);
    v.zoom_out(None);
    v.zoom_out(None);
    assert_eq!(v.zoom(), 512_000);
}

#[test]
fn a_step_in_and_back_out_is_where_it_started() {
    for start in [MIN_ZOOM, 33_333, ONE, 3 * ONE, 5 * ONE] {
        let mut v = view((800, 600), (1600, 1200), 1);
        v.zoom_to(start, None);
        let mut k = 0;
        while k < 6 && !v.at_max() {
            v.zoom_in(None);
            k += 1;
        }
        let top = v.zoom();
        for _ in 0..k {
            v.zoom_out(None);
        }
        let back = v.zoom();
        assert!(
            (back - start).abs() <= i64::from(k) * 2,
            "{start} -> {top} -> {back}"
        );
    }
}

#[test]
fn zoom_stops_at_one_percent_and_thirty_two_hundred() {
    let mut v = view((800, 600), (1600, 1200), 1);
    for _ in 0..200 {
        v.zoom_in(Some((10, 10)));
    }
    assert_eq!(v.zoom(), MAX_ZOOM);
    assert!(v.at_max() && !v.at_min());
    v.zoom_in(None);
    assert_eq!(v.zoom(), MAX_ZOOM);
    for _ in 0..400 {
        v.zoom_out(Some((790, 590)));
    }
    assert_eq!(v.zoom(), MIN_ZOOM);
    assert!(v.at_min());
    v.zoom_out(None);
    assert_eq!(v.zoom(), MIN_ZOOM);
    // Asked for directly: held to the ends, never wrapped.
    v.zoom_to(i64::MAX, None);
    assert_eq!(v.zoom(), MAX_ZOOM);
    v.zoom_to(i64::MIN, None);
    assert_eq!(v.zoom(), MIN_ZOOM);
    v.zoom_to(0, None);
    assert_eq!(v.zoom(), MIN_ZOOM);
    v.zoom_to(-5, Some((i64::MAX, i64::MIN)));
    assert_eq!(v.zoom(), MIN_ZOOM);
    // At 1% a 1600x1200 image is 16x12.
    assert_eq!(v.rect().w, 16);
}

#[test]
fn the_point_under_the_pointer_stays_under_it() {
    let mut v = view((800, 600), (1600, 1200), 1);
    v.actual_size(None);
    for (px, py) in [(0, 0), (123, 45), (400, 300), (799, 599), (650, 20)] {
        let mut w = v;
        let before = under(&w, px, py);
        w.zoom_in(Some((px, py)));
        let after = under(&w, px, py);
        // Within a pixel of image: the offset is whole px.
        assert!(
            (before.0 - after.0).abs() <= 1000 && (before.1 - after.1).abs() <= 1000,
            "{px},{py}: {before:?} {after:?}"
        );
        w.zoom_out(Some((px, py)));
        let back = under(&w, px, py);
        assert!((before.0 - back.0).abs() <= 1500 && (before.1 - back.1).abs() <= 1500);
    }
    // From fit, the first step is anchored too.
    let mut f = view((800, 600), (1600, 1200), 1);
    let before = under(&f, 100, 100);
    f.zoom_in(Some((100, 100)));
    let after = under(&f, 100, 100);
    assert!((before.0 - after.0).abs() <= 1000 && (before.1 - after.1).abs() <= 1000);
}

#[test]
fn panning_never_lets_the_image_fully_leave() {
    let mut v = view((800, 600), (1600, 1200), 1);
    v.actual_size(None);
    v.pan(-1_000_000, -1_000_000);
    let rc = v.rect();
    assert_eq!((rc.x, rc.y), (KEEP - 1600, KEEP - 1200));
    assert_eq!(rc.x + rc.w, KEEP, "KEEP px of it are left");
    v.pan(i64::MAX, i64::MAX);
    let rc = v.rect();
    assert_eq!((rc.x, rc.y), (800 - KEEP, 600 - KEEP));
    v.pan(i64::MIN, i64::MIN);
    assert_eq!(v.rect().x, KEEP - 1600);
    // A smaller step moves it by that much.
    let mut v = view((800, 600), (1600, 1200), 1);
    v.actual_size(None);
    let a = v.rect();
    v.pan(-10, 25);
    assert_eq!((v.rect().x, v.rect().y), (a.x - 10, a.y + 25));
    // A fitted image does not move, and one smaller than the window is
    // held in the middle.
    let mut f = view((800, 600), (100, 100), 1);
    f.pan(300, 300);
    assert_eq!(f.rect(), r(350, 250, 100, 100));
    f.actual_size(None);
    f.pan(300, -300);
    assert_eq!(f.rect(), r(350, 250, 100, 100));
    // A window smaller than KEEP keeps the whole window's worth.
    let mut s = view((20, 20), (1000, 1000), 1);
    s.actual_size(None);
    s.pan(-100_000, 100_000);
    let rc = s.rect();
    assert_eq!((rc.x + rc.w, rc.y), (20, 0));
}

#[test]
fn a_very_tall_thin_image() {
    let mut v = view((800, 600), (1, 65_535), 1);
    assert_eq!(v.zoom(), MIN_ZOOM, "fit would be 0.9%, held at 1%");
    let rc = v.rect();
    assert_eq!((rc.w, rc.h), (1, 655));
    assert_eq!(rc.x, 399);
    v.actual_size(None);
    assert_eq!(v.rect().h, 65_535);
    v.pan(0, i64::MIN);
    assert_eq!(v.rect().y, KEEP - 65_535);
    v.pan(0, i64::MAX);
    assert_eq!(v.rect().y, 600 - KEEP);
    for _ in 0..40 {
        v.zoom_in(Some((400, 300)));
    }
    assert_eq!(v.rect().h, 65_535 * 32);
    assert_eq!(v.rect().w, 32);
    // And wide.
    let v = view((800, 600), (65_535, 1), 1);
    assert_eq!(v.rect().h, 1);
}

#[test]
fn nothing_to_show_is_not_a_panic() {
    for (win, img) in [
        ((800, 600), (0, 0)),
        ((0, 0), (100, 100)),
        ((0, 0), (0, 0)),
        ((800, 600), (0, 50)),
        ((800, 600), (50, 0)),
    ] {
        let mut v = view(win, img, 6);
        assert!(v.is_empty());
        assert!(v.zoom() >= MIN_ZOOM && v.zoom() <= MAX_ZOOM);
        v.zoom_in(None);
        v.zoom_out(Some((5, 5)));
        v.actual_size(None);
        v.pan(10, -10);
        v.rotate_cw();
        v.rotate_ccw();
        v.fit();
        v.resize(0, 0);
        v.resize(10, 10);
        let rc = v.rect();
        assert!(rc.w >= 0 && rc.h >= 0);
    }
    let v = View::new(800, 600);
    assert!(v.is_empty());
    assert_eq!(v.rect().w, 0);
}

#[test]
fn a_resized_window_refits_or_keeps_its_middle() {
    let mut v = view((800, 600), (1600, 1200), 1);
    v.resize(400, 300);
    assert_eq!(v.rect(), r(0, 0, 400, 300));
    assert!(v.is_fit());
    v.resize(2000, 2000);
    assert_eq!(v.zoom(), ONE);
    assert_eq!(v.rect(), r(200, 400, 1600, 1200));
    let mut z = view((800, 600), (1600, 1200), 1);
    z.actual_size(None);
    z.pan(-100, -50);
    let mid = |v: &View| {
        let rc = v.rect();
        (
            rc.x + rc.w / 2 - i64::from(v.window().0) / 2,
            rc.y + rc.h / 2 - i64::from(v.window().1) / 2,
        )
    };
    let before = mid(&z);
    z.resize(1000, 700);
    assert_eq!(z.zoom(), ONE);
    let after = mid(&z);
    assert!(
        (before.0 - after.0).abs() <= 1 && (before.1 - after.1).abs() <= 1,
        "{before:?} {after:?}"
    );
}

#[test]
fn exif_orientation_and_the_turns_compose() {
    // Exif 6: the stored 400x200 shows as 200x400.
    let mut v = view((800, 600), (400, 200), 6);
    assert_eq!(v.size(), (200, 400));
    assert_eq!(v.orientation().to_exif(), 6);
    assert_eq!(v.rect(), r(300, 100, 200, 400));
    v.rotate_cw();
    assert_eq!(v.size(), (400, 200));
    assert_eq!(v.orientation().to_exif(), 3);
    assert_eq!(v.rect(), r(200, 200, 400, 200));
    v.rotate_cw();
    assert_eq!(v.orientation().to_exif(), 8);
    v.rotate_cw();
    v.rotate_cw();
    assert_eq!(v.orientation().to_exif(), 6, "four turns are none");
    assert_eq!(v.turned_quarters(), 0);
    v.rotate_ccw();
    assert_eq!(v.turned_quarters(), 3);
    assert_eq!(v.orientation().to_exif(), 1);
    // A mirrored picture turns the same way round.
    let m = view((800, 600), (400, 200), 2);
    assert!(m.orientation().mirrored());
    let mut m = m;
    m.rotate_cw();
    assert_eq!(m.orientation().to_exif(), 7);
    // Opening a new image forgets the turns.
    v.rotate_cw();
    v.open(10, 20, 1);
    assert_eq!(v.turned_quarters(), 0);
    assert_eq!(v.size(), (10, 20));
    // Zoomed, a turn keeps the image's middle where it was.
    let mut z = view((800, 600), (1600, 1200), 1);
    z.actual_size(None);
    z.pan(-100, 40);
    let mid = |v: &View| {
        let rc = v.rect();
        (rc.x + rc.w / 2, rc.y + rc.h / 2)
    };
    let before = mid(&z);
    z.rotate_cw();
    assert_eq!(z.size(), (1200, 1600));
    let after = mid(&z);
    assert!((before.0 - after.0).abs() <= 1 && (before.1 - after.1).abs() <= 1);
}

#[test]
fn an_orientation_that_is_not_one_to_eight_is_read_as_stored() {
    for bad in [0u32, 9, 10, 255, 256, 65_535, u32::MAX] {
        let mut v = View::new(800, 600);
        assert!(!v.open(400, 200, bad), "{bad}");
        assert_eq!(v.orientation(), Orientation::NORMAL);
        assert_eq!(v.size(), (400, 200));
    }
    for good in 1..=8u32 {
        let mut v = View::new(800, 600);
        assert!(v.open(400, 200, good));
        assert_eq!(u32::from(v.orientation().to_exif()), good);
    }
    assert_eq!(Orientation::from_exif(0), None);
    assert_eq!(Orientation::from_exif(9), None);
}

#[test]
fn the_eight_orientations_map_pixels_as_exif_says() {
    let (w, h) = (4u32, 3u32);
    type Map = fn(u32, u32, u32, u32) -> (u32, u32);
    let cases: [(u32, Map); 8] = [
        (1, |_, _, x, y| (x, y)),
        (2, |w, _, x, y| (w - 1 - x, y)),
        (3, |w, h, x, y| (w - 1 - x, h - 1 - y)),
        (4, |_, h, x, y| (x, h - 1 - y)),
        (5, |_, _, x, y| (y, x)),
        (6, |_, h, x, y| (h - 1 - y, x)),
        (7, |w, h, x, y| (h - 1 - y, w - 1 - x)),
        (8, |w, _, x, y| (y, w - 1 - x)),
    ];
    for (n, f) in cases {
        let o = Orientation::from_exif(n).unwrap();
        let (sw, sh) = o.size(w, h);
        let mut seen = [[false; 4]; 4];
        for y in 0..h {
            for x in 0..w {
                let got = o.map(w, h, x, y);
                assert_eq!(got, f(w, h, x, y), "exif {n} ({x},{y})");
                assert!(got.0 < sw && got.1 < sh);
                assert!(!seen[got.1 as usize][got.0 as usize], "a bijection");
                seen[got.1 as usize][got.0 as usize] = true;
            }
        }
        assert_eq!(o.to_exif() as u32, n);
        assert_eq!(o.swaps(), matches!(n, 5..=8));
    }
}

#[test]
fn turns_are_a_group() {
    for n in 1..=8u32 {
        let o = Orientation::from_exif(n).unwrap();
        assert_eq!(o.rotated(4), o);
        assert_eq!(o.rotated(-4), o);
        assert_eq!(o.rotated(1).rotated(-1), o);
        assert_eq!(
            o.rotated(i32::MAX).rotated(1),
            o.rotated(i32::MAX.wrapping_add(1).rem_euclid(4))
                .rotated(0)
                .rotated(0)
        );
        for k in -9..=9 {
            let t = o.rotated(k);
            assert!((1..=8).contains(&t.to_exif()));
            assert_eq!(t.mirrored(), o.mirrored());
            assert_eq!(Orientation::from_exif(u32::from(t.to_exif())), Some(t));
        }
    }
    assert_eq!(
        Orientation::from_exif(1)
            .unwrap()
            .rotated(i32::MIN)
            .quarters(),
        0
    );
}
