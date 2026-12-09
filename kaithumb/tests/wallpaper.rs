//! Wallpaper modes against goldens made here: a reference that samples the
//! picture where the mode says it should, bilinearly, in linear light, in
//! `f64` with `powf`, so the tests do not lean on the crate's own tables.

use kaithumb::wallpaper::{Mode, Screen, wallpaper};
use kaithumb::{Limits, Orientation, Source};

fn lim() -> Limits {
    Limits::default()
}

fn dec(c: u8) -> f64 {
    let v = f64::from(c) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn enc(l: f64) -> u8 {
    let v = l.clamp(0.0, 1.0);
    let e = if v <= 0.0031308 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (e * 255.0).round() as u8
}

/// A picture of w x h opaque pixels from `f(x, y)`.
fn picture(w: u32, h: u32, f: &dyn Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
    let mut v = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let [r, g, b] = f(x, y);
            v.extend([r, g, b, 255]);
        }
    }
    v
}

/// The 6 x 4 picture: a ramp in red along x, in green along y, and a blue that
/// differs by corner, so no two modes can be mistaken for one another.
fn p6x4() -> Vec<u8> {
    picture(6, 4, &|x, y| {
        [(x * 50) as u8, (y * 80) as u8, ((x + y) % 2 * 200) as u8]
    })
}

fn src(w: u32, h: u32, rgba: &[u8]) -> Source<'_> {
    Source {
        width: w,
        height: h,
        rgba,
    }
}

/// A screen whose physical size is the logical one at `scale`, rounded down.
fn screen(x: i32, y: i32, w: i32, h: i32, scale: u32) -> Screen {
    let p = |l: i32| (i64::from(l) * i64::from(scale) / 120).max(1) as u32;
    Screen {
        x,
        y,
        w,
        h,
        scale,
        pw: p(w),
        ph: p(h),
    }
}

fn one(mode: Mode, w: i32, h: i32, pic: &[u8], pw: u32, ph: u32) -> Vec<u8> {
    let out = wallpaper(
        &src(pw, ph, pic),
        None,
        None,
        mode,
        &[screen(0, 0, w, h, 120)],
        &lim(),
    )
    .unwrap();
    assert_eq!((out[0].width, out[0].height), (w as u32, h as u32));
    assert_eq!(out[0].rgba.len(), (w * h * 4) as usize);
    out.into_iter().next().unwrap().rgba
}

/// The picture sampled bilinearly (centres at half pixels, edges held) at
/// `(sx, sy)` source pixels, as sRGB.
fn sample(pic: &[u8], w: u32, h: u32, sx: f64, sy: f64) -> [u8; 3] {
    let (fx, fy) = (sx - 0.5, sy - 0.5);
    let (ix, iy) = (fx.floor(), fy.floor());
    let (tx, ty) = (fx - ix, fy - iy);
    let at = |x: f64, y: f64, c: usize| {
        let x = (x as i64).clamp(0, i64::from(w) - 1) as usize;
        let y = (y as i64).clamp(0, i64::from(h) - 1) as usize;
        dec(pic[(y * w as usize + x) * 4 + c])
    };
    [0, 1, 2].map(|c| {
        let top = at(ix, iy, c) * (1.0 - tx) + at(ix + 1.0, iy, c) * tx;
        let bot = at(ix, iy + 1.0, c) * (1.0 - tx) + at(ix + 1.0, iy + 1.0, c) * tx;
        enc(top * (1.0 - ty) + bot * ty)
    })
}

/// The reference render of the part `[ax, ax + lx] x [ay, ay + ly]` of the picture
/// (source px) onto `pw` x `ph`.
fn reference(pic: &[u8], w: u32, h: u32, win: [f64; 4], pw: u32, ph: u32) -> Vec<u8> {
    let mut v = Vec::new();
    for y in 0..ph {
        for x in 0..pw {
            let sx = win[0] + (f64::from(x) + 0.5) * win[2] / f64::from(pw);
            let sy = win[1] + (f64::from(y) + 0.5) * win[3] / f64::from(ph);
            let [r, g, b] = sample(pic, w, h, sx, sy);
            v.extend([r, g, b, 255]);
        }
    }
    v
}

fn near(a: &[u8], b: &[u8], tol: i32, what: &str) {
    assert_eq!(a.len(), b.len(), "{what}");
    let worst = a
        .iter()
        .zip(b)
        .map(|(x, y)| (i32::from(*x) - i32::from(*y)).abs())
        .max()
        .unwrap_or(0);
    assert!(
        worst <= tol,
        "{what}: worst difference {worst} (bound {tol})"
    );
}

const BG: [u8; 4] = [20, 30, 40, 255];

fn px(buf: &[u8], w: usize, x: usize, y: usize) -> [u8; 4] {
    let at = (y * w + x) * 4;
    [buf[at], buf[at + 1], buf[at + 2], buf[at + 3]]
}

#[test]
fn stretch_gives_the_whole_picture_at_the_screens_size() {
    let pic = p6x4();
    let got = one(Mode::Stretch, 12, 12, &pic, 6, 4);
    near(
        &got,
        &reference(&pic, 6, 4, [0.0, 0.0, 6.0, 4.0], 12, 12),
        2,
        "12x12",
    );
    let got = one(Mode::Stretch, 5, 3, &pic, 6, 4);
    near(
        &got,
        &reference(&pic, 6, 4, [0.0, 0.0, 6.0, 4.0], 5, 3),
        3,
        "5x3",
    );
}

#[test]
fn fill_covers_the_screen_and_crops_the_centre() {
    let pic = p6x4();
    // A square screen: the picture is the wider, so its height is whole and
    // 4 of its 6 columns show, from the 2nd.
    let got = one(Mode::Fill, 12, 12, &pic, 6, 4);
    near(
        &got,
        &reference(&pic, 6, 4, [1.0, 0.0, 4.0, 4.0], 12, 12),
        2,
        "12x12",
    );
    // A wide screen: the width is whole, 2 of the 4 rows show, from the 2nd.
    let got = one(Mode::Fill, 12, 4, &pic, 6, 4);
    near(
        &got,
        &reference(&pic, 6, 4, [0.0, 1.0, 6.0, 2.0], 12, 4),
        2,
        "12x4",
    );
    // A tall one.
    let got = one(Mode::Fill, 3, 9, &pic, 6, 4);
    let lw = 4.0 * 3.0 / 9.0;
    near(
        &got,
        &reference(&pic, 6, 4, [(6.0 - lw) / 2.0, 0.0, lw, 4.0], 3, 9),
        2,
        "3x9",
    );
    // The same aspect is a stretch.
    let got = one(Mode::Fill, 12, 8, &pic, 6, 4);
    near(
        &got,
        &reference(&pic, 6, 4, [0.0, 0.0, 6.0, 4.0], 12, 8),
        2,
        "12x8",
    );
}

#[test]
fn fit_letterboxes_in_the_colour_given() {
    let pic = p6x4();
    // 12 x 12: the picture is 12 x 8, 2 rows of colour above and 2 below.
    let got = one(Mode::Fit(BG), 12, 12, &pic, 6, 4);
    for y in 0..12 {
        for x in 0..12 {
            if !(2..10).contains(&y) {
                assert_eq!(px(&got, 12, x, y), BG, "({x},{y})");
            }
        }
    }
    let inner = &got[2 * 12 * 4..10 * 12 * 4];
    near(
        inner,
        &reference(&pic, 6, 4, [0.0, 0.0, 6.0, 4.0], 12, 8),
        2,
        "12x8",
    );
    // 12 x 4: 6 x 4 (the picture's own size, not enlarged more than the screen
    // allows), 3 columns of colour each side.
    let got = one(Mode::Fit(BG), 12, 4, &pic, 6, 4);
    for y in 0..4 {
        for x in (0..3).chain(9..12) {
            assert_eq!(px(&got, 12, x, y), BG, "({x},{y})");
        }
    }
    // The picture is enlarged when the screen is larger: 30 x 20 inside 30 x 24,
    // two rows of colour above and below.
    let got = one(Mode::Fit(BG), 30, 24, &pic, 6, 4);
    for x in [0, 15, 29] {
        assert_eq!(px(&got, 30, x, 0), BG);
        assert_eq!(px(&got, 30, x, 1), BG);
        assert_ne!(px(&got, 30, x, 2), BG);
        assert_ne!(px(&got, 30, x, 21), BG);
        assert_eq!(px(&got, 30, x, 22), BG);
        assert_eq!(px(&got, 30, x, 23), BG);
    }
    // A colour with alpha is laid as it is.
    let clear = [1, 2, 3, 0];
    let got = one(Mode::Fit(clear), 12, 12, &pic, 6, 4);
    assert_eq!(px(&got, 12, 0, 0), clear);
}

#[test]
fn center_keeps_the_pictures_own_pixels() {
    let pic = p6x4();
    // 10 x 8: the picture at (2, 2), exactly, the colour around it.
    let got = one(Mode::Center(BG), 10, 8, &pic, 6, 4);
    for y in 0..8 {
        for x in 0..10 {
            let inside = (2..8).contains(&x) && (2..6).contains(&y);
            let want = if inside {
                let at = ((y - 2) * 6 + (x - 2)) * 4;
                [pic[at], pic[at + 1], pic[at + 2], pic[at + 3]]
            } else {
                BG
            };
            assert_eq!(px(&got, 10, x, y), want, "({x},{y})");
        }
    }
    // 4 x 2: the middle of the picture, columns 1..5 and rows 1..3.
    let got = one(Mode::Center(BG), 4, 2, &pic, 6, 4);
    for y in 0..2 {
        for x in 0..4 {
            let at = ((y + 1) * 6 + (x + 1)) * 4;
            assert_eq!(px(&got, 4, x, y), [pic[at], pic[at + 1], pic[at + 2], 255]);
        }
    }
    // Wider than the screen, shorter: crops one way, colours the other.
    let got = one(Mode::Center(BG), 4, 8, &pic, 6, 4);
    assert_eq!(px(&got, 4, 0, 0), BG);
    assert_eq!(px(&got, 4, 0, 2), [pic[4], pic[5], pic[6], 255]);
}

#[test]
fn tile_repeats_and_wraps_at_the_edges() {
    let pic = p6x4();
    let got = one(Mode::Tile, 14, 9, &pic, 6, 4);
    for y in 0..9usize {
        for x in 0..14usize {
            let at = ((y % 4) * 6 + (x % 6)) * 4;
            assert_eq!(
                px(&got, 14, x, y),
                [pic[at], pic[at + 1], pic[at + 2], pic[at + 3]],
                "({x},{y})"
            );
        }
    }
    // A screen narrower than the picture: its top left, no repeat.
    let got = one(Mode::Tile, 4, 3, &pic, 6, 4);
    for y in 0..3usize {
        for x in 0..4usize {
            let at = (y * 6 + x) * 4;
            assert_eq!(px(&got, 4, x, y), [pic[at], pic[at + 1], pic[at + 2], 255]);
        }
    }
    // Exactly one tile, and a screen that ends mid-tile one way only.
    let got = one(Mode::Tile, 6, 5, &pic, 6, 4);
    assert_eq!(px(&got, 6, 5, 4), px(&got, 6, 5, 0));
    assert_eq!(px(&got, 6, 0, 4), px(&got, 6, 0, 0));
}

#[test]
fn the_screens_scale_sets_its_physical_size() {
    let pic = p6x4();
    for (scale, pw, ph) in [
        (120u32, 100u32, 50u32),
        (150, 125, 62),
        (240, 200, 100),
        (360, 300, 150),
    ] {
        let out = wallpaper(
            &src(6, 4, &pic),
            None,
            None,
            Mode::Fill,
            &[screen(0, 0, 100, 50, scale)],
            &lim(),
        )
        .unwrap();
        assert_eq!((out[0].width, out[0].height), (pw, ph), "{scale}");
    }
    // One buffer a screen, in order, each at its own size.
    let out = wallpaper(
        &src(6, 4, &pic),
        None,
        None,
        Mode::Stretch,
        &[screen(0, 0, 10, 10, 120), screen(10, 0, 20, 5, 240)],
        &lim(),
    )
    .unwrap();
    assert_eq!(
        out.iter().map(|t| (t.width, t.height)).collect::<Vec<_>>(),
        [(10, 10), (40, 10)]
    );
}

#[test]
fn orientation_turns_the_picture_first() {
    // 2 x 1, red then blue; orientation 6 (rotate 90 clockwise) makes it 1 x 2:
    // red above blue.
    let pic = [250u8, 0, 0, 255, 0, 0, 250, 255];
    let s = src(2, 1, &pic);
    let out = wallpaper(
        &s,
        Orientation::from_code(6),
        None,
        Mode::Stretch,
        &[screen(0, 0, 4, 4, 120)],
        &lim(),
    )
    .unwrap();
    let t = &out[0].rgba;
    assert!(px(t, 4, 1, 0)[0] > 200 && px(t, 4, 1, 0)[2] < 50, "top");
    assert!(px(t, 4, 1, 3)[2] > 200 && px(t, 4, 1, 3)[0] < 50, "bottom");
}

/// A logical position's source coordinates in a span over `u` (x, y, w, h) of a
/// picture of `w` x `h`: the picture covers `u`, centred.
fn span_map(w: f64, h: f64, u: [f64; 4]) -> impl Fn(f64, f64) -> (f64, f64) {
    let s = (u[2] / w).max(u[3] / h);
    let (vw, vh) = (u[2] / s, u[3] / s);
    let (x0, y0) = ((w - vw) / 2.0, (h - vh) / 2.0);
    move |lx, ly| (x0 + (lx - u[0]) / s, y0 + (ly - u[1]) / s)
}

#[test]
fn span_is_one_picture_across_screens_of_different_sizes_and_scales() {
    // 20 x 10, a ramp across (red by x, green by y), blue by checker.
    let pic = picture(20, 10, &|x, y| {
        [
            (x * 12) as u8,
            (y * 25) as u8,
            ((x / 4 + y / 3) % 2 * 160) as u8,
        ]
    });
    // Two screens: 800 x 600 at 1.0 and 1000 x 500 at 2.0, the second lower by 100.
    let a = screen(0, 0, 800, 600, 120);
    let b = screen(800, 100, 1000, 500, 240);
    let out = wallpaper(&src(20, 10, &pic), None, None, Mode::Span, &[a, b], &lim()).unwrap();
    assert_eq!((out[0].width, out[0].height), (800, 600));
    assert_eq!((out[1].width, out[1].height), (2000, 1000));
    // The union is 1800 x 600; the picture's aspect is 2, the union's 3, so the
    // whole width shows and 2/3 of the height.
    let map = span_map(20.0, 10.0, [0.0, 0.0, 1800.0, 600.0]);
    for (t, s, scale) in [(&out[0], a, 1.0), (&out[1], b, 2.0)] {
        let mut worst = 0i32;
        for y in (0..t.height).step_by(7) {
            for x in (0..t.width).step_by(5) {
                let lx = f64::from(s.x) + (f64::from(x) + 0.5) / scale;
                let ly = f64::from(s.y) + (f64::from(y) + 0.5) / scale;
                let (sx, sy) = map(lx, ly);
                let want = sample(&pic, 20, 10, sx, sy);
                let got = px(&t.rgba, t.width as usize, x as usize, y as usize);
                for c in 0..3 {
                    worst = worst.max((i32::from(want[c]) - i32::from(got[c])).abs());
                }
            }
        }
        assert!(worst <= 2, "scale {scale}: worst {worst}");
    }
    // No seam: the last column of the first screen and the first of the second
    // (their rows at the same logical y) differ by what the ramp gives for a
    // pixel of 1/1 and 1/2 logical px, which is under 1 step of red per 12.
    for ly in [100.5f64, 300.5, 599.5] {
        let ya = ly as usize;
        let yb = ((ly - 100.0) * 2.0) as usize;
        let ea = px(&out[0].rgba, 800, 799, ya);
        let eb = px(&out[1].rgba, 2000, 0, yb);
        assert!(
            (i32::from(ea[0]) - i32::from(eb[0])).abs() <= 2,
            "red at {ly}"
        );
        assert!(
            (i32::from(ea[1]) - i32::from(eb[1])).abs() <= 3,
            "green at {ly}"
        );
    }
}

#[test]
fn span_over_a_big_picture_and_across_a_gap() {
    // A downscale: a 2000 x 1000 ramp over two screens with a gap between them.
    let pic = picture(2000, 1000, &|x, _| [(x * 255 / 1999) as u8, 90, 200]);
    let a = screen(0, 0, 300, 200, 120);
    let b = screen(500, 0, 300, 200, 120);
    let out = wallpaper(
        &src(2000, 1000, &pic),
        None,
        None,
        Mode::Span,
        &[a, b],
        &lim(),
    )
    .unwrap();
    // Union 800 x 200 (aspect 4 against 2): the whole width, half the height.
    // Red follows the x position on the desk, gap or not: screen b's first
    // column is at 500 of 800 = 62.5% of the picture.
    let r = |t: &kaithumb::Thumb, x: usize| px(&t.rgba, t.width as usize, x, 100)[0];
    let red_at = |lx: f64| (lx / 800.0 * 255.0).round() as i32;
    assert!((i32::from(r(&out[0], 0)) - red_at(0.5)).abs() <= 3);
    assert!((i32::from(r(&out[0], 299)) - red_at(299.5)).abs() <= 3);
    assert!((i32::from(r(&out[1], 0)) - red_at(500.5)).abs() <= 3);
    assert!((i32::from(r(&out[1], 299)) - red_at(799.5)).abs() <= 3);
}

#[test]
fn a_screens_buffer_is_its_physical_size_at_fractional_scales() {
    // The desk's logical rectangle is floor(physical * 120 / scale); the buffer
    // is the physical size the screen has, not floor(logical * scale / 120).
    let pic = p6x4();
    let mut rebuilt_short = 0;
    for scale in [210u32, 270, 330] {
        for (pw, ph) in [(3840i32, 2160i32), (2560, 1600), (3000, 2000)] {
            let (w, h) = (
                deskcore::upscale::logical(pw, scale),
                deskcore::upscale::logical(ph, scale),
            );
            if i64::from(w) * i64::from(scale) / 120 != i64::from(pw) {
                rebuilt_short += 1;
            }
            let sc = Screen {
                x: 0,
                y: 0,
                w,
                h,
                scale,
                pw: pw as u32,
                ph: ph as u32,
            };
            for mode in [
                Mode::Fill,
                Mode::Stretch,
                Mode::Fit(BG),
                Mode::Center(BG),
                Mode::Tile,
                Mode::Span,
            ] {
                // Small screens would do; these are the real sizes, so cut them to
                // the 1/16 scale of the same shape to keep the test quick.
                let q = Screen {
                    pw: sc.pw / 16,
                    ph: sc.ph / 16,
                    ..sc
                };
                let out = wallpaper(&src(6, 4, &pic), None, None, mode, &[q], &lim()).unwrap();
                assert_eq!(
                    (out[0].width, out[0].height),
                    (q.pw, q.ph),
                    "{mode:?} {scale}"
                );
            }
            // And the full size once.
            let out =
                wallpaper(&src(6, 4, &pic), None, None, Mode::Stretch, &[sc], &lim()).unwrap();
            assert_eq!(
                (out[0].width, out[0].height),
                (pw as u32, ph as u32),
                "{scale}"
            );
        }
    }
    // The rule really does lose pixels, so the test bites (4K at 210 is 3839).
    assert!(rebuilt_short >= 3, "{rebuilt_short}");
    assert_eq!(deskcore::upscale::logical(3840, 210) * 210 / 120, 3839);
}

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
fn a_span_over_2_pow_21_logical_px_matches_the_continuous_map() {
    // The rational window's numerators pass 64 bits here (the taps' `(at - lo)
    // << 16` is about 2^72): a 16384 x 16 picture over two 2^19 logical px screens, one at each
    // corner of a desk 2^21 square, each 4369 px (scale 1/120) a side. The
    // picture covers the desk by its height, so 16 of its 16384 columns show,
    // which ramp in red 15 a column.
    let pic = picture(16_384, 16, &|x, _| {
        [((x as i32 - 8_176) * 15).clamp(0, 255) as u8, 70, 200]
    });
    let a = screen(-(1 << 20), -(1 << 20), 1 << 19, 1 << 19, 1);
    let b = screen(
        (1 << 20) - (1 << 19),
        (1 << 20) - (1 << 19),
        1 << 19,
        1 << 19,
        1,
    );
    let t = wallpaper(
        &src(16_384, 16, &pic),
        None,
        None,
        Mode::Span,
        &[a, b],
        &lim(),
    )
    .unwrap();
    let map = span_map(
        16_384.0,
        16.0,
        [-1_048_576.0, -1_048_576.0, 2_097_152.0, 2_097_152.0],
    );
    for (t, s) in t.iter().zip([a, b]) {
        assert_eq!((t.width, t.height), (4369, 4369));
        let mut worst = 0i32;
        for y in (0..4369usize).step_by(211) {
            for x in (0..4369usize).step_by(97) {
                let lx = f64::from(s.x) + (x as f64 + 0.5) * f64::from(s.w) / 4369.0;
                let ly = f64::from(s.y) + (y as f64 + 0.5) * f64::from(s.h) / 4369.0;
                let (sx, sy) = map(lx, ly);
                let want = sample(&pic, 16_384, 16, sx, sy);
                let got = px(&t.rgba, 4369, x, y);
                worst = worst.max((i32::from(want[0]) - i32::from(got[0])).abs());
            }
        }
        assert!(worst <= 2, "worst {worst}");
    }
    // The two screens show different parts of the ramp (A the left of the 16
    // columns, B the right).
    assert!(px(&t[0].rgba, 4369, 100, 100)[0] < px(&t[1].rgba, 4369, 100, 100)[0]);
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
