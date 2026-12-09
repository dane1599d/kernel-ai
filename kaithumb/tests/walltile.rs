//! Wallpaper Center and Tile: the logical scale, the desk's phase, and what happens across scales.

mod wallkit;
use wallkit::*;

#[test]
fn center_and_tile_keep_one_picture_pixel_to_a_logical_px() {
    let pic = p6x4();
    // 6 x 4 at scale 2.0 is 12 x 8 device px: the picture stretched to that,
    // centred, on a 20 x 16 device (10 x 8 logical) screen.
    let two = screen(0, 0, 10, 8, 240);
    let got = wallpaper(
        &src(6, 4, &pic),
        None,
        None,
        Mode::Center(BG),
        &[two],
        &lim(),
    )
    .unwrap();
    let t = &got[0];
    assert_eq!((t.width, t.height), (20, 16));
    let inner: Vec<u8> = (4..12)
        .flat_map(|y| t.rgba[(y * 20 + 4) * 4..(y * 20 + 16) * 4].to_vec())
        .collect();
    near(
        &inner,
        &reference(&pic, 6, 4, [0.0, 0.0, 6.0, 4.0], 12, 8),
        2,
        "centred at 2.0",
    );
    for (x, y) in [(0, 0), (3, 8), (16, 8), (19, 15), (10, 3), (10, 12)] {
        assert_eq!(px(&t.rgba, 20, x, y), BG, "({x},{y})");
    }
    // A mixed-scale desk: the same logical extent, whatever the scale.
    let a = screen(0, 0, 10, 8, 120);
    let got = wallpaper(
        &src(6, 4, &pic),
        None,
        None,
        Mode::Center(BG),
        &[a, screen(10, 0, 10, 8, 240)],
        &lim(),
    )
    .unwrap();
    let extent = |t: &kaithumb::Thumb, scale: usize| {
        let (mut lo, mut hi) = (usize::MAX, 0);
        for x in 0..t.width as usize {
            if px(&t.rgba, t.width as usize, x, t.height as usize / 2) != BG {
                lo = lo.min(x);
                hi = hi.max(x);
            }
        }
        ((hi + 1 - lo) * 120 / scale, lo * 120 / scale)
    };
    assert_eq!(extent(&got[0], 120), (6, 2));
    assert_eq!(extent(&got[1], 240), (6, 2));
    // A picture bigger than the screen in logical px is cropped at the centre,
    // at the scale: 6 logical px of picture on a 4 logical px screen at 1.5.
    let got = wallpaper(
        &src(6, 4, &pic),
        None,
        None,
        Mode::Center(BG),
        &[screen(0, 0, 4, 2, 180)],
        &lim(),
    )
    .unwrap();
    assert_eq!((got[0].width, got[0].height), (6, 3));
    // Tile at 2.0: a 12 x 8 tile (the picture's logical size at that scale).
    let tile = wallpaper(
        &src(6, 4, &pic),
        None,
        None,
        Mode::Tile,
        &[screen(0, 0, 14, 9, 240)],
        &lim(),
    )
    .unwrap();
    let t = &tile[0];
    let one = reference(&pic, 6, 4, [0.0, 0.0, 6.0, 4.0], 12, 8);
    for y in 0..18usize {
        for x in 0..28usize {
            let at = ((y % 8) * 12 + (x % 12)) * 4;
            let got = px(&t.rgba, 28, x, y);
            let want = [one[at], one[at + 1], one[at + 2]];
            assert!(
                (0..3).all(|c| (i32::from(got[c]) - i32::from(want[c])).abs() <= 1),
                "({x},{y}): {got:?} {want:?}"
            );
        }
    }
}

#[test]
fn a_tile_continues_across_screens_from_the_desks_origin() {
    let pic = p6x4();
    let tile_px = |x: usize, y: usize| {
        let at = ((y % 4) * 6 + (x % 6)) * 4;
        [pic[at], pic[at + 1], pic[at + 2], 255]
    };
    // Two 10 x 8 screens side by side at 1.0: the second starts at column 10 of
    // the pattern, 4 into a tile (10 % 6).
    let (a, b) = (screen(0, 0, 10, 8, 120), screen(10, 0, 10, 8, 120));
    let t = wallpaper(&src(6, 4, &pic), None, None, Mode::Tile, &[a, b], &lim()).unwrap();
    for y in 0..8 {
        for x in 0..10 {
            assert_eq!(px(&t[0].rgba, 10, x, y), tile_px(x, y));
            assert_eq!(px(&t[1].rgba, 10, x, y), tile_px(x + 10, y), "({x},{y})");
        }
    }
    // Below and to the right, and with negative places: the desk's origin is the
    // smallest x and y (-7, -3), whichever order the screens are listed in.
    let c = screen(-7, -3, 7, 3, 120);
    let d = screen(0, 0, 7, 9, 120);
    let t = wallpaper(&src(6, 4, &pic), None, None, Mode::Tile, &[d, c], &lim()).unwrap();
    for y in 0..9 {
        for x in 0..7 {
            assert_eq!(
                px(&t[0].rgba, 7, x, y),
                tile_px(x + 7, y + 3),
                "d ({x},{y})"
            );
        }
    }
    for y in 0..3 {
        for x in 0..7 {
            assert_eq!(px(&t[1].rgba, 7, x, y), tile_px(x, y), "c ({x},{y})");
        }
    }
    // A mirror of the same rectangle has the same phase.
    let t = wallpaper(&src(6, 4, &pic), None, None, Mode::Tile, &[a, a], &lim()).unwrap();
    assert_eq!(t[0], t[1]);
    // A tile wider than the screen wraps inside it: a 3 x 2 screen at x = 10 of a
    // desk that starts at 0 sees columns 4, 5, 0 of the tile.
    let narrow = screen(10, 0, 3, 2, 120);
    let t = wallpaper(
        &src(6, 4, &pic),
        None,
        None,
        Mode::Tile,
        &[screen(0, 0, 1, 1, 120), narrow],
        &lim(),
    )
    .unwrap();
    for y in 0..2 {
        for x in 0..3 {
            assert_eq!(px(&t[1].rgba, 3, x, y), tile_px(x + 10, y), "({x},{y})");
        }
    }
}

#[test]
fn center_crops_at_the_scale_to_the_reference_window() {
    // 6 x 4 at 1.5 on a 4 x 2 logical (6 x 3 device) screen: the picture is 9 x 6
    // device px, the screen shows 6 x 3 of it from (1, 1), which is the source
    // window [2/3, 14/3] x [2/3, 8/3].
    let pic = p6x4();
    let sc = screen(0, 0, 4, 2, 180);
    let got = wallpaper(
        &src(6, 4, &pic),
        None,
        None,
        Mode::Center(BG),
        &[sc],
        &lim(),
    )
    .unwrap();
    assert_eq!((got[0].width, got[0].height), (6, 3));
    let want = reference(&pic, 6, 4, [2.0 / 3.0, 2.0 / 3.0, 4.0, 2.0], 6, 3);
    near(&got[0].rgba, &want, 2, "the cropped window");
    // Wider than the screen one way only: 6 x 4 at 1.5 is 9 x 6 on a 12 x 4 device
    // screen: all 9 columns, centred at 1 (3 over 2 rounds down), the middle 4 rows.
    let sc = Screen {
        pw: 12,
        ph: 4,
        ..screen(0, 0, 8, 3, 180)
    };
    let got = wallpaper(
        &src(6, 4, &pic),
        None,
        None,
        Mode::Center(BG),
        &[sc],
        &lim(),
    )
    .unwrap();
    let t = &got[0];
    assert_eq!(px(&t.rgba, 12, 0, 0), BG);
    assert_eq!(px(&t.rgba, 12, 11, 3), BG);
    let inner: Vec<u8> = (0..4)
        .flat_map(|y| t.rgba[(y * 12 + 1) * 4..(y * 12 + 10) * 4].to_vec())
        .collect();
    near(
        &inner,
        &reference(&pic, 6, 4, [0.0, 2.0 / 3.0, 6.0, 8.0 / 3.0], 9, 4),
        2,
        "9 x 4",
    );
}

#[test]
fn a_tile_across_screens_of_different_scales_starts_at_its_own_rounded_phase() {
    // The behaviour, pinned: a 3 x 1 picture; A 10 x 1 at 1.0 (period 3) and B
    // 4 x 1 logical at 1.5 (6 device px, period round(4.5) = 5), touching at
    // x = 10. B's offset in the pattern is round(10 * 1.5) = 15, which is 0 mod 5,
    // so B starts a fresh tile: its first column is the tile's first, where an
    // exact fractional period would have put it 1 in. Continuity holds between
    // screens of the same scale only.
    let pic = picture(3, 1, &|x, _| [(x * 100 + 20) as u8, 60, 90]);
    let a = Screen {
        pw: 10,
        ph: 1,
        ..screen(0, 0, 10, 1, 120)
    };
    let b = Screen {
        pw: 6,
        ph: 1,
        ..screen(10, 0, 4, 1, 180)
    };
    let t = wallpaper(&src(3, 1, &pic), None, None, Mode::Tile, &[a, b], &lim()).unwrap();
    // A: period 3.
    for x in 0..10 {
        assert_eq!(
            px(&t[0].rgba, 10, x, 0)[0],
            (x % 3 * 100 + 20) as u8,
            "A {x}"
        );
    }
    // B: the picture scaled to 5 x 1 device px, repeated from column 15 % 5 = 0.
    let one = reference(&pic, 3, 1, [0.0, 0.0, 3.0, 1.0], 5, 1);
    for x in 0..6usize {
        let at = (x % 5) * 4;
        let got = px(&t[1].rgba, 6, x, 0);
        assert!(
            (i32::from(got[0]) - i32::from(one[at])).abs() <= 1,
            "B {x}: {got:?}"
        );
    }
}

#[test]
fn a_tile_across_touching_screens_of_one_fractional_scale_repeats_no_column() {
    // 3840 x 2160 panels at 1.75 have a logical width of 2194 and a physical
    // width of 3840 (2194 * 210 / 120 is 3839): the second panel starts at
    // logical 2194, device round(2194 * 1.75) = 3840, where the first ended.
    let pic = picture(5, 1, &|x, _| [(x * 50 + 10) as u8, 80, 80]);
    let w = 2194;
    let mk = |x: i32| Screen {
        x,
        y: 0,
        w,
        h: 1,
        scale: 210,
        pw: 3840,
        ph: 1,
    };
    let t = wallpaper(
        &src(5, 1, &pic),
        None,
        None,
        Mode::Tile,
        &[mk(0), mk(w)],
        &lim(),
    )
    .unwrap();
    // The period is round(5 * 1.75) = 9 device px: column 3840 of the desk is the
    // pattern's 3840 % 9 = 3 and the last of the first panel is 3839 % 9 = 2.
    let a_last = px(&t[0].rgba, 3840, 3839, 0);
    let b_first = px(&t[1].rgba, 3840, 0, 0);
    let b_second = px(&t[1].rgba, 3840, 1, 0);
    let col = |c: usize| px(&t[0].rgba, 3840, c, 0);
    assert_eq!(a_last, col(3839 % 9));
    assert_eq!(b_first, col(3840 % 9));
    assert_eq!(b_second, col(3841 % 9));
    assert_ne!(a_last, b_first);
}
