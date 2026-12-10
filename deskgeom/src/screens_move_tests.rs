//! A pointer leaving its screen by the first px past the edge on its way: a
//! slanting or overshooting move across a shared edge crosses, and one that
//! leaves by a row no screen shares stays.

use crate::screens::{Pointer, Screens};
use crate::screens_tests::{big, hd, spec, two};

/// `s.move_by` on (screen, x, y) triples.
fn mv(s: &Screens, (screen, x, y): (u32, i32, i32), dx: i32, dy: i32) -> (u32, i32, i32) {
    let q = s.move_by(Pointer { screen, x, y }, dx, dy);
    (q.screen, q.x, q.y)
}

#[test]
fn a_move_that_leaves_by_a_shared_edge_crosses_however_it_slants_or_overshoots() {
    let s = two(hd(2, 1920, 0));
    // Right with a push up (or down) along the top (or bottom) row: it leaves
    // by the right edge before it would reach the row past the top.
    assert_eq!(mv(&s, (1, 1919, 0), 3, -1), (2, 2, 0));
    assert_eq!(mv(&s, (1, 1919, 1079), 3, 1), (2, 2, 1079));
    // Thrown past screen 2: on its far edge; at 3.0, its last physical column.
    assert_eq!(mv(&s, (1, 1900, 500), 2500, 0), (2, 1919, 500));
    let t = two(big(2, 1920, 0));
    assert_eq!(mv(&t, (1, 1900, 500), 2500, 0), (2, 5759, 1500));
    assert_eq!(mv(&t, (1, 1900, 500), 2500, 9000), (2, 5759, 3239));
    // A slide along the top or bottom row carries on onto screen 2.
    for (y, dy) in [(0, -1), (1079, 1)] {
        let mut p = (1, 1700, y);
        for _ in 0..50 {
            p = mv(&s, p, 6, dy);
        }
        assert_eq!(p, (2, 80, y), "row {y}");
    }
    // A shorter screen beside a taller one, either way round: every row they
    // share, thrown 5000 px right, ends on the other's far edge.
    for (a, b) in [(1080, 540), (540, 1080)] {
        let s = Screens::new(
            &[spec(1, 1920, a, 0, 0, 0), spec(2, 1920, b, 0, 1920, 0)],
            1,
        )
        .unwrap();
        assert!(!s.snapped());
        for y in 0..540 {
            assert_eq!(
                mv(&s, (1, 1919, y), 5000, 0),
                (2, 1919, y),
                "{a} {b} row {y}"
            );
        }
    }
}

#[test]
fn a_slanting_move_off_an_unshared_row_stays_on_its_screen() {
    // 1920 x 540 right of 1920 x 1080. Up and right at 45 degrees from x =
    // 1919 leaves by the row above: from row 540 or higher it crosses, from a
    // lower row it stays, though the point it was moved to may be on screen
    // 2. From row 0 it leaves by the corner, which no screen holds.
    let s = two(spec(2, 1920, 540, 0, 1920, 0));
    assert_eq!(mv(&s, (1, 1919, 545), 10, -10), (1, 1919, 535));
    assert_eq!(mv(&s, (1, 1919, 541), 10, -10), (1, 1919, 531));
    assert_eq!(mv(&s, (1, 1919, 540), 10, -10), (2, 9, 530));
    // Right 3 and up 1 from row 540 is a third of a row up at x = 1920: still
    // row 540 (cut toward where it started), so it stays.
    assert_eq!(mv(&s, (1, 1919, 540), 3, -1), (1, 1919, 539));
    for y in 0..1080 {
        for k in [1, 10, 500] {
            let want = if (1..=540).contains(&y) {
                (2, k - 1, (y - k).max(0))
            } else {
                (1, 1919, (y - k).max(0))
            };
            assert_eq!(mv(&s, (1, 1919, y), k, -k), want, "row {y} by {k}");
        }
    }
}

#[test]
fn the_physical_px_past_the_last_logical_px_cross_along_an_edge_and_off_it() {
    // 2560 x 1600 over 452 mm (1.5, 1706 x 1066 logical), 1920 x 1066 right of
    // it bottom-aligned, and 1706 x 900 below it right-aligned. Column 2559
    // and row 1599 are in the last logical px, which those screens share.
    let s = Screens::new(
        &[
            spec(1, 2560, 1600, 452, 0, 0),
            spec(2, 1920, 1066, 0, 1706, 0),
            spec(3, 1706, 900, 0, 0, 1066),
        ],
        1,
    )
    .unwrap();
    assert!(!s.snapped());
    assert_eq!(mv(&s, (1, 2559, 1599), 1, 0), (2, 0, 1065));
    assert_eq!(mv(&s, (1, 2559, 1599), 0, 1), (3, 1705, 0));
    // Every row of the right edge, and every column of the bottom one.
    for y in 0..1600 {
        let want = (2, 0, (y * 2 / 3).min(1065));
        assert_eq!(mv(&s, (1, 2559, y), 1, 0), want, "row {y}");
    }
    for x in 0..2560 {
        let want = (3, (x * 2 / 3).min(1705), 0);
        assert_eq!(mv(&s, (1, x, 1599), 0, 1), want, "column {x}");
    }
    // Pushed along the bottom row, it crosses.
    let mut p = (1, 2500, 1599);
    for _ in 0..50 {
        p = mv(&s, p, 3, 0);
    }
    assert_eq!(p, (2, 90, 1065));
}

#[test]
fn a_pointer_wiggling_across_an_edge_at_one_and_a_quarter_comes_back() {
    // Two 2560 x 1440 at 1.25 (2048 x 1152 logical), the second a row lower.
    let s = Screens::new(
        &[
            spec(1, 2560, 1440, 0, 0, 0),
            spec(2, 2560, 1440, 0, 2048, 1),
        ],
        1,
    )
    .unwrap();
    assert!(!s.snapped());
    // Row 0 of screen 2 is logical row 1: on screen 1 that is physical rows 2
    // and 3 (1.25 to 2.5), so it lands on 2, a row screen 2 shares.
    let q = mv(&s, (2, 0, 0), -1, 0);
    assert_eq!(q, (1, 2559, 2));
    assert_eq!(mv(&s, q, 1, 0), (2, 0, 0));
    let row = |(screen, x, y): (u32, i32, i32)| s.shared(Pointer { screen, x, y }).unwrap().y;
    // Each row screen 2 shares: one wiggle keeps its logical row, and ten more
    // move it no further.
    for y in 0..1439 {
        let q = mv(&s, (2, 0, y), -1, 0);
        assert_eq!((q.0, q.1, row(q)), (1, 2559, row((2, 0, y))), "row {y}");
        let b = mv(&s, q, 1, 0);
        assert_eq!((b.0, b.1, row(b)), (2, 0, row((2, 0, y))), "row {y}");
        let mut w = b;
        for _ in 0..10 {
            w = mv(&s, mv(&s, w, -1, 0), 1, 0);
        }
        assert_eq!(w, b, "row {y}");
    }
    // Its last row is logical row 1152, past screen 1's last.
    assert_eq!(mv(&s, (2, 0, 1439), -1, 0), (2, 0, 1439));
}

#[test]
fn a_screen_under_one_logical_px_tall_is_left_only_past_it() {
    // 5760 x 2 over 508 mm is 3.0: one logical row, which physical rows 0 to
    // 2 are all in. 1920 x 1080 is below it.
    let s = Screens::new(&[spec(1, 5760, 2, 508, 0, 0), hd(2, 0, 1)], 1).unwrap();
    assert!(!s.snapped());
    // One px down is still in its own logical row: it stays, not moved back
    // to the first physical px of that row.
    assert_eq!(mv(&s, (1, 5, 1), 0, 1), (1, 5, 1));
    // Two down is past it, so on screen 2.
    assert_eq!(mv(&s, (1, 5, 1), 0, 2), (2, 1, 0));
    assert_eq!(mv(&s, (1, 5, 0), 0, 3), (2, 1, 0));
    assert_eq!(mv(&s, (1, 5, 1), 30, 3), (2, 11, 0));
}

#[test]
fn a_pointer_off_its_screen_thrown_anywhere_lands_on_a_real_px() {
    // Made by hand, not by `move_by`: it is taken from its nearest px.
    let s = two(spec(2, 1920, 540, 0, 1920, 0));
    let far = [i32::MIN, -1, 0, 1919, 1920, i32::MAX];
    for x in far {
        for y in far {
            for dx in far {
                for dy in far {
                    let (id, qx, qy) = mv(&s, (1, x, y), dx, dy);
                    let t = s.get(id).unwrap();
                    assert!(
                        (0..t.width as i32).contains(&qx) && (0..t.height as i32).contains(&qy),
                        "{x} {y} by {dx} {dy}: {id} {qx} {qy}"
                    );
                }
            }
        }
    }
}
