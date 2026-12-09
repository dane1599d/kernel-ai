//! The magnifier's geometry: zoom, the source rectangle, the lens, what the
//! view follows, and the map back to the screen.

use kaimagnify::{Follow, Magnifier, Mode, Point, Rect, STEPS};

fn p(x: i32, y: i32) -> Point {
    Point { x, y }
}
fn r(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect::new(x, y, w, h)
}

fn full(w: i32, h: i32, percent: u32) -> Magnifier {
    let mut m = Magnifier::new(w, h);
    m.set_percent(percent);
    m
}

fn lens(w: i32, h: i32, lw: i32, lh: i32, percent: u32) -> Magnifier {
    let mut m = full(w, h, percent);
    m.set_mode(Mode::Lens { w: lw, h: lh });
    m
}

#[test]
fn zoom_goes_in_steps_from_100_to_1600_and_stops() {
    let mut m = Magnifier::new(1920, 1080);
    assert_eq!(m.percent(), 100);
    assert!(m.at_min() && !m.at_max());
    m.zoom_out();
    assert_eq!(m.percent(), 100);
    let mut seen = [0u32; 13];
    for s in &mut seen {
        *s = m.percent();
        m.zoom_in();
    }
    assert_eq!(seen, STEPS);
    assert_eq!(m.percent(), 1600);
    assert!(m.at_max());
    for _ in 0..50 {
        m.zoom_in();
    }
    assert_eq!(m.percent(), 1600);
    for _ in 0..50 {
        m.zoom_out();
    }
    assert_eq!(m.percent(), 100);
    // Asked for directly: the nearest step, past either end the end.
    for (ask, got) in [
        (0, 100),
        (99, 100),
        (100, 100),
        (110, 100),
        (113, 125),
        (140, 150),
        (175, 200),
        (176, 200),
        (1599, 1600),
        (1600, 1600),
        (1601, 1600),
        (u32::MAX, 1600),
    ] {
        m.set_percent(ask);
        assert_eq!(m.percent(), got, "{ask}");
    }
    assert_eq!(STEPS[0], 100);
    assert_eq!(STEPS[STEPS.len() - 1], 1600);
    assert!(STEPS.windows(2).all(|w| w[0] < w[1]));
}

#[test]
fn the_source_is_the_screen_over_the_zoom_and_stays_on_it() {
    // 1920x1080 at 200%: a 960x540 part, centred on the pointer.
    let mut m = full(1920, 1080, 200);
    m.pointer_moved(p(960, 540));
    assert_eq!(m.source(), r(480, 270, 960, 540));
    assert_eq!(m.output(), r(0, 0, 1920, 1080));
    // At 100% it is the whole screen wherever the pointer is.
    let mut one = full(1920, 1080, 100);
    one.pointer_moved(p(5, 5));
    assert_eq!(one.source(), r(0, 0, 1920, 1080));
    // Rounded up, so the zoomed view covers the output: 1081 / 3 = 360.33.
    let mut t = full(1920, 1081, 300);
    t.pointer_moved(p(960, 540));
    assert_eq!(t.source().h, 361);
    assert_eq!(t.source().w, 640);
    // The pointer at each corner: the source stays against that corner.
    let mut m = full(1920, 1080, 400);
    for (pt, want) in [
        (p(0, 0), r(0, 0, 480, 270)),
        (p(1919, 0), r(1440, 0, 480, 270)),
        (p(0, 1079), r(0, 810, 480, 270)),
        (p(1919, 1079), r(1440, 810, 480, 270)),
    ] {
        m.pointer_moved(pt);
        assert_eq!(m.source(), want, "{pt:?}");
    }
    // Every pointer position in a small screen keeps it inside, at every step.
    for pct in STEPS {
        let mut m = full(97, 61, pct);
        for y in -3..65 {
            for x in -3..100 {
                m.pointer_moved(p(x, y));
                let s = m.source();
                assert!(
                    s.x >= 0 && s.y >= 0 && s.right() <= 97 && s.bottom() <= 61,
                    "{pct}% {x},{y}: {s:?}"
                );
                assert!(s.w >= 1 && s.h >= 1);
            }
        }
    }
}

#[test]
fn the_lens_sits_on_the_pointer_and_never_leaves_the_screen() {
    let mut m = lens(1920, 1080, 400, 300, 200);
    m.pointer_moved(p(960, 540));
    assert_eq!(m.lens(), Some(r(760, 390, 400, 300)));
    assert_eq!(m.output(), r(760, 390, 400, 300));
    assert_eq!(m.source(), r(860, 465, 200, 150));
    // At each corner and past it.
    for (pt, want) in [
        (p(0, 0), r(0, 0, 400, 300)),
        (p(1919, 0), r(1520, 0, 400, 300)),
        (p(0, 1079), r(0, 780, 400, 300)),
        (p(1919, 1079), r(1520, 780, 400, 300)),
        (p(-500, -500), r(0, 0, 400, 300)),
        (p(i32::MAX, i32::MAX), r(1520, 780, 400, 300)),
        (p(i32::MIN, i32::MAX), r(0, 780, 400, 300)),
    ] {
        m.pointer_moved(pt);
        assert_eq!(m.lens(), Some(want), "{pt:?}");
    }
    // A lens bigger than the screen is the screen's size.
    let mut big = lens(640, 480, 10_000, 10_000, 300);
    big.pointer_moved(p(10, 10));
    assert_eq!(big.lens(), Some(r(0, 0, 640, 480)));
    assert_eq!(big.source().w, 214);
    let mut wide = lens(640, 480, i32::MAX, 100, 100);
    wide.pointer_moved(p(600, 450));
    assert_eq!(wide.lens(), Some(r(0, 380, 640, 100)));
    // No lens in full-screen mode, or of no size.
    assert_eq!(full(640, 480, 100).lens(), None);
    for (lw, lh) in [
        (0, 100),
        (100, 0),
        (-5, 100),
        (100, -5),
        (i32::MIN, i32::MIN),
    ] {
        let m = lens(640, 480, lw, lh, 200);
        assert_eq!(m.lens(), None, "{lw}x{lh}");
        assert_eq!(m.source(), Rect::default());
        assert_eq!(m.to_source(p(5, 5)), None);
    }
    // Every pointer position keeps the lens whole on the screen.
    let mut m = lens(97, 61, 40, 30, 150);
    for y in -5..70 {
        for x in -5..105 {
            m.pointer_moved(p(x, y));
            let l = m.lens().unwrap();
            assert!(
                l.x >= 0
                    && l.y >= 0
                    && l.right() <= 97
                    && l.bottom() <= 61
                    && (l.w, l.h) == (40, 30)
            );
        }
    }
}

#[test]
fn the_view_follows_whichever_moved_last() {
    let mut m = full(1920, 1080, 400);
    assert_eq!(m.follow(), Follow::Pointer);
    m.pointer_moved(p(100, 100));
    assert_eq!(m.source(), r(0, 0, 480, 270));
    assert!(m.caret_moved(r(1000, 500, 2, 20)));
    assert_eq!(m.follow(), Follow::Caret);
    assert_eq!(m.source(), r(761, 375, 480, 270));
    assert!(m.focus_moved(r(1500, 800, 100, 40)));
    assert_eq!(m.follow(), Follow::Focus);
    assert_eq!(m.source(), r(1310, 685, 480, 270));
    m.pointer_moved(p(960, 540));
    assert_eq!(m.follow(), Follow::Pointer);
    assert_eq!(m.source(), r(720, 405, 480, 270));
    // A focus rectangle bigger than the view shows its top-left corner.
    assert!(m.focus_moved(r(300, 200, 1000, 700)));
    assert_eq!(m.source(), r(300, 200, 480, 270));
    // The lens stays on the pointer while the source follows the caret.
    let mut l = lens(1920, 1080, 400, 300, 200);
    l.pointer_moved(p(200, 200));
    l.caret_moved(r(1000, 600, 2, 20));
    assert_eq!(l.lens(), Some(r(0, 50, 400, 300)));
    assert_eq!(l.source(), r(901, 535, 200, 150));
}

#[test]
fn a_rect_off_the_screen_or_empty_moves_nothing_or_is_a_point() {
    let mut m = full(1920, 1080, 400);
    m.pointer_moved(p(960, 540));
    let before = (m.source(), m.follow());
    for bad in [
        r(5000, 5000, 10, 10),
        r(-100, -100, 50, 50),
        r(1920, 0, 10, 10),
        r(0, 1080, 10, 10),
        r(0, 0, -5, 10),
        r(0, 0, 10, -5),
        r(i32::MAX, i32::MAX, 10, 10),
        r(i32::MIN, i32::MIN, 10, 10),
        r(i32::MAX, 0, i32::MAX, 10),
    ] {
        assert!(!m.caret_moved(bad), "{bad:?}");
        assert!(!m.focus_moved(bad), "{bad:?}");
        assert_eq!((m.source(), m.follow()), before, "{bad:?}");
    }
    // 0 x 0 on the screen is a point; off the screen it is nothing.
    assert!(m.focus_moved(r(100, 100, 0, 0)));
    assert_eq!(m.follow(), Follow::Focus);
    assert_eq!(m.source(), r(0, 0, 480, 270));
    assert!(!m.focus_moved(r(2000, 100, 0, 0)));
    // A rect partly on the screen is cut to it.
    assert!(m.caret_moved(r(-100, -100, 150, 150)));
    assert_eq!(m.source(), r(0, 0, 480, 270));
    assert!(m.caret_moved(r(1900, 1060, 500, 500)));
    assert_eq!(m.source(), r(1440, 810, 480, 270));
    // A huge rect covers the screen and shows its top-left.
    assert!(
        !m.caret_moved(r(i32::MIN, i32::MIN, i32::MAX, i32::MAX)),
        "it ends just left of the screen"
    );
    assert!(m.caret_moved(r(0, 0, i32::MAX, i32::MAX)));
    assert_eq!(m.source(), r(0, 0, 480, 270));
}

#[test]
fn a_tiny_or_empty_screen() {
    for (w, h) in [(1, 1), (1, 100), (100, 1), (0, 0), (0, 5), (-5, -5)] {
        for mode in [Mode::Full, Mode::Lens { w: 50, h: 50 }] {
            for pct in STEPS {
                let mut m = Magnifier::new(w, h);
                m.set_mode(mode);
                m.set_percent(pct);
                m.pointer_moved(p(0, 0));
                m.pointer_moved(p(w, h));
                m.caret_moved(r(0, 0, 10, 10));
                m.focus_moved(r(-1, -1, 0, 0));
                let (s, o) = (m.source(), m.output());
                assert!(s.w >= 0 && s.h >= 0 && o.w >= 0 && o.h >= 0, "{w}x{h}");
                if w >= 1 && h >= 1 {
                    assert!(
                        s.x >= 0
                            && s.y >= 0
                            && s.right() <= i64::from(w)
                            && s.bottom() <= i64::from(h)
                    );
                }
                let _ = m.to_source(p(0, 0));
                let _ = m.to_output(p(0, 0));
                m.resize(w + 1, h + 1);
                m.resize(0, 0);
            }
        }
    }
    let m = Magnifier::new(1, 1);
    assert_eq!(m.source(), r(0, 0, 1, 1));
    assert_eq!(m.to_source(p(0, 0)), Some(p(0, 0)));
    assert_eq!(m.to_source(p(1, 0)), None);
    let e = Magnifier::new(0, 0);
    assert_eq!(e.source(), Rect::default());
    assert_eq!(e.to_source(p(0, 0)), None);
}

#[test]
fn a_point_in_the_zoomed_view_maps_to_its_screen_pixel() {
    // 200% centred: output pixel (x, y) is source pixel (480 + x/2, 270 + y/2).
    let mut m = full(1920, 1080, 200);
    m.pointer_moved(p(960, 540));
    assert_eq!(m.to_source(p(0, 0)), Some(p(480, 270)));
    assert_eq!(m.to_source(p(1, 1)), Some(p(480, 270)));
    assert_eq!(m.to_source(p(2, 3)), Some(p(481, 271)));
    assert_eq!(m.to_source(p(1919, 1079)), Some(p(1439, 809)));
    assert_eq!(m.to_source(p(1920, 0)), None);
    assert_eq!(m.to_source(p(-1, 0)), None);
    assert_eq!(m.to_source(p(i32::MIN, i32::MAX)), None);
    // And back, to the block's first pixel.
    assert_eq!(m.to_output(p(480, 270)), Some(p(0, 0)));
    assert_eq!(m.to_output(p(481, 271)), Some(p(2, 2)));
    assert_eq!(m.to_output(p(479, 270)), None);
    assert_eq!(m.to_output(p(1440, 270)), None);
    // In a lens the output is the lens, in screen coordinates.
    let mut l = lens(1920, 1080, 400, 300, 200);
    l.pointer_moved(p(960, 540));
    assert_eq!(l.to_source(p(760, 390)), Some(p(860, 465)));
    assert_eq!(l.to_source(p(759, 390)), None);
    assert_eq!(l.to_source(p(1159, 689)), Some(p(1059, 614)));
    assert_eq!(l.to_source(p(1160, 689)), None);
}

#[test]
fn to_output_then_to_source_is_the_same_pixel_at_every_zoom() {
    for pct in STEPS {
        for mode in [Mode::Full, Mode::Lens { w: 71, h: 53 }] {
            let mut m = Magnifier::new(197, 103);
            m.set_mode(mode);
            m.set_percent(pct);
            for (px, py) in [(0, 0), (98, 51), (196, 102), (30, 90)] {
                m.pointer_moved(p(px, py));
                let src = m.source();
                let mut shown = 0;
                for y in src.y..src.bottom() as i32 {
                    for x in src.x..src.right() as i32 {
                        if let Some(o) = m.to_output(p(x, y)) {
                            shown += 1;
                            assert!(m.output().contains(o));
                            assert_eq!(m.to_source(o), Some(p(x, y)), "{pct}% {mode:?} ({x},{y})");
                        }
                    }
                }
                assert!(shown > 0);
                // Every output pixel maps into the source.
                let out = m.output();
                for y in out.y..out.bottom() as i32 {
                    for x in out.x..out.right() as i32 {
                        let s = m.to_source(p(x, y)).unwrap();
                        assert!(src.contains(s), "{pct}% ({x},{y}) -> {s:?} not in {src:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn a_screen_resize_holds_what_is_followed_to_it() {
    let mut m = full(1920, 1080, 200);
    m.pointer_moved(p(1900, 1000));
    m.caret_moved(r(1800, 900, 10, 20));
    m.resize(800, 600);
    assert_eq!(m.screen(), r(0, 0, 800, 600));
    assert!(m.pointer().x < 800 && m.pointer().y < 600);
    let s = m.source();
    assert!(s.right() <= 800 && s.bottom() <= 600);
    assert_eq!((s.w, s.h), (400, 300));
}
