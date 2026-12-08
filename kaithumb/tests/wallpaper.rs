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

fn screen(x: i32, y: i32, w: i32, h: i32, scale: u32) -> Screen {
    Screen { x, y, w, h, scale }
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
