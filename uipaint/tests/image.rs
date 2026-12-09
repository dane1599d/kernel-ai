//! `Op::Image` drawn from an RGBA8 buffer: goldens at 1.0, 1.5 and 2.0, the
//! exact cases a golden cannot show, hostile input, and the cost.

use gfx2d::text::{Fonts, Text};
use gfx2d::{Canvas, Image, Rect};
use sha2::{Digest, Sha256};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::path::PathBuf;
use uikit::geom::Rect as Logical;
use uikit::list::{DisplayList, Group, Op};
use uipaint::image::{Fit, ImageError, Images, Img, MAX_SIDE, draw};
use uipaint::{Painter, Scale};

struct Counting;
thread_local! {
    static ASKED: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ASKED.with(|a| a.set(a.get() + l.size()));
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        ASKED.with(|a| a.set(a.get() + n));
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

const OPAQUE: u32 = 0xFF << 24;

fn golden(name: &str, img: &Image) {
    let mut hash = Sha256::new();
    for p in &img.px {
        hash.update(p.to_le_bytes());
    }
    let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(format!("{name}.sha256"));
    if std::env::var_os("UIPAINT_BLESS").is_some() {
        std::fs::write(&path, format!("{got}\n")).unwrap();
        let ppm = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../target")
            .join(format!("uipaint-{name}.ppm"));
        let mut out: Vec<u8> = format!("P6\n{} {}\n255\n", img.w, img.h).into_bytes();
        for p in &img.px {
            out.extend([(p >> 16) as u8, (p >> 8) as u8, *p as u8]);
        }
        let _ = std::fs::write(ppm, out);
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(got, want.trim(), "{name}: set UIPAINT_BLESS=1 and review");
}

/// A picture of its own: red along x, green along y, a half-transparent column
/// band, and a transparent corner.
fn picture(w: u32, h: u32) -> Vec<u8> {
    let mut v = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let r = (x * 255 / (w - 1).max(1)) as u8;
            let g = (y * 255 / (h - 1).max(1)) as u8;
            let a = if x < w / 4 && y < h / 4 {
                0
            } else if x / 3 % 4 == 1 {
                128
            } else {
                255
            };
            v.extend([r, g, 128, a]);
        }
    }
    v
}

/// A canvas of `w` x `h` with a diagonal gradient behind.
fn backdrop(w: i32, h: i32) -> Image {
    let mut img = Image::new(w, h);
    for y in 0..h {
        for x in 0..w {
            img.px[(y * w + x) as usize] =
                OPAQUE | (((x * 3) as u32 & 255) << 16) | (((y * 3) as u32 & 255) << 8) | 0x40;
        }
    }
    img
}

fn draw_ok(img: &mut Image, dst: Rect, clip: Rect, pic: &Img) {
    draw(&mut img.canvas(), dst, clip, pic).unwrap();
}

#[test]
fn goldens_at_each_scale_for_contain_and_cover() {
    let rgba = picture(20, 15);
    for (name, scale) in [("1x", 120), ("1.5x", 180), ("2x", 240)] {
        let s = Scale::of(scale);
        let size = s.rect(Logical::new(0, 0, 48, 36));
        for (fit, tag) in [(Fit::Contain, "contain"), (Fit::Cover, "cover")] {
            let mut img = backdrop(size.w, size.h);
            // A wide slot, so Contain has bars and Cover cuts.
            let dst = s.rect(Logical::new(4, 4, 40, 18));
            let pic = Img {
                width: 20,
                height: 15,
                rgba: &rgba,
                fit,
            };
            let all = img.bounds();
            draw_ok(&mut img, dst, all, &pic);
            golden(&format!("image-{tag}-{name}"), &img);
        }
    }
}

fn at(img: &Image, x: i32, y: i32) -> u32 {
    img.px[(y * img.w + x) as usize]
}

fn solid(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    (0..w * h).flat_map(|_| rgba).collect()
}

#[test]
fn one_to_one_is_exact_and_a_flat_colour_stays_flat_at_every_size() {
    let rgba = picture(7, 5);
    let mut img = Image::new(7, 5);
    let pic = Img {
        width: 7,
        height: 5,
        rgba: &rgba,
        fit: Fit::Contain,
    };
    let all = img.bounds();
    draw_ok(&mut img, all, all, &pic);
    // Opaque pixels are copied as they are; the half-transparent ones are
    // premultiplied over black.
    for y in 0..5 {
        for x in 0..7 {
            let i = (y * 7 + x) as usize * 4;
            let [r, g, b, a] = [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]].map(u32::from);
            let p = |c: u32| (c * a + 127) / 255;
            // Over a transparent canvas the alpha is the source's.
            let a_out = a;
            let want = (a_out << 24) | (p(r) << 16) | (p(g) << 8) | p(b);
            assert_eq!(at(&img, x, y), want, "{x},{y}");
        }
    }
    // Flat grey from every source size to every box: flat grey.
    for (sw, sh) in [(1, 1), (2, 3), (9, 4), (64, 64), (300, 2), (2, 300)] {
        let flat = solid(sw, sh, [90, 90, 90, 255]);
        for (dw, dh) in [(1, 1), (5, 7), (33, 20), (100, 100)] {
            for fit in [Fit::Contain, Fit::Cover] {
                let mut img = Image::new(dw, dh);
                let pic = Img {
                    width: sw,
                    height: sh,
                    rgba: &flat,
                    fit,
                };
                let all = img.bounds();
                draw_ok(&mut img, all, all, &pic);
                let want = OPAQUE | 0x5A5A5A;
                let covered = (0..dh).flat_map(|y| (0..dw).map(move |x| (x, y)));
                for (x, y) in covered {
                    let p = at(&img, x, y);
                    // Contain leaves bars (untouched, 0) beside the picture; every
                    // pixel it did draw is the flat colour, and Cover draws all.
                    assert!(
                        p == want || (fit == Fit::Contain && p == 0),
                        "{sw}x{sh} -> {dw}x{dh} at {x},{y}: {p:08x}"
                    );
                    assert!(fit == Fit::Contain || p == want);
                }
            }
        }
    }
}

#[test]
fn shrinking_by_two_is_the_mean_of_the_box() {
    // A 4x2 black and white checker to 2x1: every box holds two of each: grey.
    let mut rgba = Vec::new();
    for y in 0..2 {
        for x in 0..4 {
            let v = if (x + y) % 2 == 0 { 0 } else { 255 };
            rgba.extend([v, v, v, 255]);
        }
    }
    let mut img = Image::new(2, 1);
    let pic = Img {
        width: 4,
        height: 2,
        rgba: &rgba,
        fit: Fit::Contain,
    };
    let all = img.bounds();
    draw_ok(&mut img, all, all, &pic);
    for x in 0..2 {
        let p = at(&img, x, 0);
        let c = p & 255;
        assert!((127..=128).contains(&c) && p >> 24 == 255, "{p:08x}");
    }
}

#[test]
fn a_translucent_edge_keeps_no_dark_fringe() {
    // Opaque red beside a transparent pixel whose colour is black: shrunk to one
    // pixel, red at half coverage (premultiplied), not dark red.
    let rgba = [255, 0, 0, 255, 0, 0, 0, 0];
    let mut img = Image::new(1, 1);
    img.px[0] = OPAQUE;
    let pic = Img {
        width: 2,
        height: 1,
        rgba: &rgba,
        fit: Fit::Contain,
    };
    let all = img.bounds();
    draw_ok(&mut img, all, all, &pic);
    let p = img.px[0];
    // Over opaque black: red is half of 255, green and blue nothing; had the
    // black been mixed in straight, the red would be a quarter.
    assert_eq!(p >> 24, 255);
    assert!((127..=128).contains(&((p >> 16) & 255)), "{p:08x}");
    assert_eq!(p & 0xFFFF, 0);
}

#[test]
fn alpha_zero_leaves_the_canvas_and_255_replaces_it() {
    let mut img = backdrop(8, 8);
    let before = img.clone();
    let all = img.bounds();
    let clear = solid(4, 4, [10, 20, 30, 0]);
    draw_ok(
        &mut img,
        all,
        all,
        &Img {
            width: 4,
            height: 4,
            rgba: &clear,
            fit: Fit::Cover,
        },
    );
    assert_eq!(img, before);
    let ink = solid(4, 4, [10, 20, 30, 255]);
    draw_ok(
        &mut img,
        Rect::new(2, 2, 4, 4),
        all,
        &Img {
            width: 4,
            height: 4,
            rgba: &ink,
            fit: Fit::Contain,
        },
    );
    assert_eq!(at(&img, 3, 3), OPAQUE | (10 << 16) | (20 << 8) | 30);
    assert_eq!(at(&img, 1, 1), at(&before, 1, 1));
    assert_eq!(at(&img, 6, 6), at(&before, 6, 6));
}

#[test]
fn contain_and_cover_centre_and_keep_the_aspect() {
    // A 2x1 white picture in a 10x10 rect: Contain is 10x5, rows 2..7.
    let white = solid(2, 1, [255, 255, 255, 255]);
    let all = Rect::new(0, 0, 10, 10);
    let mut img = Image::new(10, 10);
    draw_ok(
        &mut img,
        all,
        all,
        &Img {
            width: 2,
            height: 1,
            rgba: &white,
            fit: Fit::Contain,
        },
    );
    for y in 0..10 {
        let row_on = (2..7).contains(&y);
        for x in 0..10 {
            assert_eq!(at(&img, x, y) != 0, row_on, "{x},{y}");
        }
    }
    // Cover is 20x10 centred: the whole rect, with the overhang cut.
    let mut img = Image::new(10, 10);
    draw_ok(
        &mut img,
        all,
        all,
        &Img {
            width: 2,
            height: 1,
            rgba: &white,
            fit: Fit::Cover,
        },
    );
    assert!(img.px.iter().all(|&p| p == OPAQUE | 0xFFFFFF));
    // A square picture in a tall rect, Contain: centred in x and y.
    let mut img = Image::new(6, 12);
    let sq = solid(1, 1, [255, 255, 255, 255]);
    draw_ok(
        &mut img,
        Rect::new(0, 0, 6, 12),
        Rect::new(0, 0, 6, 12),
        &Img {
            width: 1,
            height: 1,
            rgba: &sq,
            fit: Fit::Contain,
        },
    );
    let lit = |y| (0..6).all(|x| at(&img, x, y) != 0);
    assert!((0..12).filter(|&y| lit(y)).eq(3..9));
}

#[test]
fn the_clip_and_the_frame_bound_what_is_drawn() {
    let ink = solid(2, 2, [255, 255, 255, 255]);
    let pic = Img {
        width: 2,
        height: 2,
        rgba: &ink,
        fit: Fit::Cover,
    };
    let mut img = Image::new(10, 10);
    draw_ok(
        &mut img,
        Rect::new(0, 0, 10, 10),
        Rect::new(3, 3, 4, 4),
        &pic,
    );
    let lit: Vec<(i32, i32)> = (0..10)
        .flat_map(|y| (0..10).map(move |x| (x, y)))
        .filter(|&(x, y)| at(&img, x, y) != 0)
        .collect();
    assert_eq!(lit.len(), 16);
    assert!(
        lit.iter()
            .all(|&(x, y)| (3..7).contains(&x) && (3..7).contains(&y))
    );
    // A rect half off the frame, and entirely off it, in every direction.
    for dst in [
        Rect::new(-5, -5, 10, 10),
        Rect::new(5, 5, 10, 10),
        Rect::new(-1000, -1000, 5, 5),
        Rect::new(1000, 1000, 5, 5),
        Rect::new(i32::MIN, i32::MIN, 10, 10),
        Rect::new(i32::MAX - 3, i32::MAX - 3, 100, 100),
        Rect::new(i32::MIN, 0, i32::MAX, 10),
        Rect::new(0, 0, i32::MAX, i32::MAX),
        Rect::new(-1_000_000, -1_000_000, 2_000_000, 2_000_000),
        Rect::new(3, 3, 0, 5),
        Rect::new(3, 3, -4, -4),
    ] {
        let mut img = Image::new(10, 10);
        let all = img.bounds();
        draw(&mut img.canvas(), dst, all, &pic).unwrap();
        for fit in [Fit::Contain, Fit::Cover] {
            let mut img = Image::new(10, 10);
            draw(&mut img.canvas(), dst, all, &Img { fit, ..pic }).unwrap();
        }
    }
    // An empty clip draws nothing.
    let mut img = Image::new(10, 10);
    draw_ok(
        &mut img,
        Rect::new(0, 0, 10, 10),
        Rect::new(5, 5, 0, 0),
        &pic,
    );
    assert!(img.px.iter().all(|&p| p == 0));
}

#[test]
fn a_picture_that_is_not_what_it_says_is_refused_before_anything_is_drawn() {
    let mut img = backdrop(8, 8);
    let before = img.clone();
    let all = img.bounds();
    let ink = solid(4, 4, [1, 2, 3, 255]);
    let mut c = img.canvas();
    let mk = |w, h, rgba| Img {
        width: w,
        height: h,
        rgba,
        fit: Fit::Contain,
    };
    assert_eq!(
        draw(&mut c, all, all, &mk(0, 0, &[])),
        Err(ImageError::Empty)
    );
    assert_eq!(
        draw(&mut c, all, all, &mk(0, 4, &ink)),
        Err(ImageError::Empty)
    );
    assert_eq!(
        draw(&mut c, all, all, &mk(4, 0, &ink)),
        Err(ImageError::Empty)
    );
    assert_eq!(
        draw(&mut c, all, all, &mk(4, 4, &ink[..63])),
        Err(ImageError::Short)
    );
    assert_eq!(
        draw(&mut c, all, all, &mk(4, 4, &[])),
        Err(ImageError::Short)
    );
    assert_eq!(
        draw(&mut c, all, all, &mk(5, 4, &ink)),
        Err(ImageError::Short)
    );
    assert_eq!(
        draw(&mut c, all, all, &mk(MAX_SIDE + 1, 1, &ink)),
        Err(ImageError::TooBig)
    );
    assert_eq!(
        draw(&mut c, all, all, &mk(1, u32::MAX, &ink)),
        Err(ImageError::TooBig)
    );
    assert_eq!(
        draw(&mut c, all, all, &mk(u32::MAX, u32::MAX, &ink)),
        Err(ImageError::TooBig)
    );
    assert_eq!(img, before);
}

#[test]
fn one_by_one_and_a_very_thin_picture() {
    // 1x1 grows to a flat block, bilinear with itself.
    let px = [200, 100, 50, 255];
    let mut img = Image::new(9, 9);
    let all = img.bounds();
    draw_ok(
        &mut img,
        all,
        all,
        &Img {
            width: 1,
            height: 1,
            rgba: &px,
            fit: Fit::Cover,
        },
    );
    assert!(
        img.px
            .iter()
            .all(|&p| p == OPAQUE | (200 << 16) | (100 << 8) | 50)
    );
    // 1 x 65535 into 100 x 100: Contain is a 1 px wide strip down the middle,
    // Cover is the 100 px wide top... of the middle of the picture.
    let thin: Vec<u8> = (0..65_535u32)
        .flat_map(|y| [(y >> 8) as u8, y as u8, 0, 255])
        .collect();
    let mut img = Image::new(100, 100);
    let all = img.bounds();
    let t = |fit| Img {
        width: 1,
        height: 65_535,
        rgba: &thin,
        fit,
    };
    draw_ok(&mut img, all, all, &t(Fit::Contain));
    let lit: Vec<i32> = (0..100).filter(|&x| at(&img, x, 50) != 0).collect();
    assert_eq!(lit, [49]);
    assert!((0..100).all(|y| at(&img, 49, y) != 0));
    let mut img = Image::new(100, 100);
    draw_ok(&mut img, all, all, &t(Fit::Cover));
    // Every pixel drawn, each row a flat colour across (the picture is 1 wide).
    for y in 0..100 {
        assert!(
            (1..100).all(|x| at(&img, x, y) == at(&img, 0, y)),
            "row {y}"
        );
    }
    // The middle of the picture, at the middle of the rect: row 50 shows near
    // y = 32767 (red 0x7F, green near 0xFF).
    let p = at(&img, 50, 50);
    assert_eq!((p >> 16) & 255, 0x7F, "{p:08x}");
}

#[test]
fn a_sixteen_megapixel_source_is_worked_out_by_its_output() {
    let big = solid(4096, 4096, [10, 200, 30, 255]);
    let mut img = Image::new(100, 100);
    let all = img.bounds();
    let pic = Img {
        width: 4096,
        height: 4096,
        rgba: &big,
        fit: Fit::Contain,
    };
    let t = std::time::Instant::now();
    draw_ok(&mut img, all, all, &pic);
    let took = t.elapsed();
    assert!(
        img.px
            .iter()
            .all(|&p| p == OPAQUE | (10 << 16) | (200 << 8) | 30)
    );
    // 10,000 output pixels of at most 64 samples: well under a second even
    // unoptimised; reading the 16 million would not be.
    assert!(took.as_millis() < 2000, "{took:?}");
    // A very large rect over a small frame costs the frame, not the rect.
    let t = std::time::Instant::now();
    let mut img = Image::new(64, 64);
    let all = img.bounds();
    draw_ok(
        &mut img,
        Rect::new(-1 << 29, -1 << 29, 1 << 30, 1 << 30),
        all,
        &pic,
    );
    assert!(t.elapsed().as_millis() < 2000);
}

#[test]
fn drawing_asks_the_allocator_for_nothing() {
    let rgba = picture(40, 30);
    let big = solid(2048, 2048, [1, 2, 3, 255]);
    let mut img = backdrop(120, 90);
    let all = img.bounds();
    ASKED.with(|a| a.set(0));
    let mut c: Canvas = img.canvas();
    for fit in [Fit::Contain, Fit::Cover] {
        draw(
            &mut c,
            Rect::new(5, 5, 100, 60),
            all,
            &Img {
                width: 40,
                height: 30,
                rgba: &rgba,
                fit,
            },
        )
        .unwrap();
        draw(
            &mut c,
            Rect::new(0, 0, 120, 90),
            all,
            &Img {
                width: 2048,
                height: 2048,
                rgba: &big,
                fit,
            },
        )
        .unwrap();
        let _ = draw(
            &mut c,
            all,
            all,
            &Img {
                width: 40,
                height: 30,
                rgba: &rgba[..10],
                fit,
            },
        );
    }
    assert_eq!(ASKED.with(Cell::get), 0);
}

struct One<'a> {
    name: &'a str,
    img: Img<'a>,
}

impl Images for One<'_> {
    fn image(&self, source: &str) -> Option<Img<'_>> {
        (source == self.name).then_some(self.img)
    }
}

#[test]
fn the_painter_draws_images_it_has_and_a_raised_box_for_the_rest() {
    let fonts = Fonts {
        sans: include_bytes!("../../assets/fonts/InterVariable.ttf"),
        mono: include_bytes!("../../assets/fonts/JetBrainsMono-Variable.ttf"),
    };
    let mut text = Text::new(fonts, true).unwrap();
    let pal = look::DARK;
    let list = DisplayList {
        groups: vec![Group {
            node: 1,
            clip: Logical::new(0, 0, 40, 20),
            bounds: Logical::new(0, 0, 40, 20),
            ops: vec![
                Op::Image {
                    rect: Logical::new(0, 0, 20, 20),
                    source: "have".into(),
                },
                Op::Image {
                    rect: Logical::new(20, 0, 20, 20),
                    source: "missing".into(),
                },
            ],
        }],
    };
    let ink = solid(2, 2, [255, 0, 0, 255]);
    let images = One {
        name: "have",
        img: Img {
            width: 2,
            height: 2,
            rgba: &ink,
            fit: Fit::Cover,
        },
    };
    for scale in [120, 180, 240] {
        let s = Scale::of(scale);
        let size = s.rect(Logical::new(0, 0, 40, 20));
        let mut img = Image::new(size.w, size.h);
        let all = img.bounds();
        let mut p = Painter {
            palette: &pal,
            text: &mut text,
            scale: s,
        };
        p.paint_with(&mut img.canvas(), &list, all, &images);
        let left = at(&img, 2, 2);
        let right = at(&img, size.w - 2, 2);
        assert_eq!(left, OPAQUE | 0xFF0000, "scale {scale}");
        assert_eq!(
            right,
            pal.get(look::Token::Raised) | OPAQUE,
            "scale {scale}"
        );
        // Without a source of pictures, both are the placeholder.
        let mut img = Image::new(size.w, size.h);
        let all = img.bounds();
        let mut p = Painter {
            palette: &pal,
            text: &mut text,
            scale: s,
        };
        p.paint(&mut img.canvas(), &list, all);
        assert_eq!(at(&img, 2, 2), right);
        // A picture that is not valid is the placeholder too.
        let bad = One {
            name: "have",
            img: Img {
                width: 2,
                height: 2,
                rgba: &ink[..3],
                fit: Fit::Cover,
            },
        };
        let mut img = Image::new(size.w, size.h);
        let all = img.bounds();
        let mut p = Painter {
            palette: &pal,
            text: &mut text,
            scale: s,
        };
        p.paint_with(&mut img.canvas(), &list, all, &bad);
        assert_eq!(at(&img, 2, 2), right);
    }
}
