//! Wallpaper calls that lie or ask too much: each is a named error or a
//! ceiling, never a panic or an overflow.

use kaithumb::wallpaper::{Mode, Screen, wallpaper};
use kaithumb::{Ceiling, Error, Limits, Source, Thumb};

/// A screen whose physical size is the logical one at `scale`, rounded down
/// (held to a u32 and at least 1, however wild the numbers).
fn s(x: i32, y: i32, w: i32, h: i32, scale: u32) -> Screen {
    let p =
        |l: i32| (i128::from(l) * i128::from(scale) / 120).clamp(1, i128::from(u32::MAX)) as u32;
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

fn pic(w: u32, h: u32) -> Vec<u8> {
    (0..w * h * 4).map(|i| (i * 7 % 251) as u8).collect()
}

fn go(mode: Mode, screens: &[Screen], l: &Limits) -> Result<Vec<Thumb>, Error> {
    let p = pic(4, 3);
    wallpaper(
        &Source {
            width: 4,
            height: 3,
            rgba: &p,
        },
        None,
        None,
        mode,
        screens,
        l,
    )
}

const MODES: [Mode; 6] = [
    Mode::Fill,
    Mode::Fit([1, 2, 3, 255]),
    Mode::Stretch,
    Mode::Center([4, 5, 6, 255]),
    Mode::Tile,
    Mode::Span,
];

#[test]
fn a_screen_that_is_not_a_screen() {
    let l = Limits::default();
    for mode in MODES {
        for bad in [
            s(0, 0, 0, 0, 120),
            s(0, 0, 0, 10, 120),
            s(0, 0, 10, 0, 120),
            s(0, 0, -1, 10, 120),
            s(0, 0, 10, -5, 120),
            s(0, 0, i32::MIN, i32::MIN, 120),
            s(0, 0, i32::MAX, 10, 120),
            s(0, 0, 10, i32::MAX, 120),
            s(i32::MAX, 0, 10, 10, 120),
            s(0, i32::MIN, 10, 10, 120),
            s(1 << 21, 0, 10, 10, 120),
            s(0, 0, 10, 10, 0),
            s(0, 0, 10, 10, 1201),
            s(0, 0, 10, 10, u32::MAX),
        ] {
            assert_eq!(
                go(mode, &[bad], &l).unwrap_err(),
                Error::Screen,
                "{mode:?} {bad:?}"
            );
            // One bad screen among good ones is as bad.
            let r = go(mode, &[s(0, 0, 8, 8, 120), bad], &l);
            assert!(
                matches!(r, Err(Error::Screen | Error::Overlap)),
                "{mode:?} {bad:?}"
            );
        }
    }
}

#[test]
fn screens_over_a_cap() {
    let l = Limits::default();
    assert_eq!(go(Mode::Fill, &[], &l).unwrap_err(), Error::Screens);
    let nine: Vec<Screen> = (0..9).map(|i| s(i * 10, 0, 10, 10, 120)).collect();
    assert_eq!(go(Mode::Fill, &nine, &l).unwrap_err(), Error::Screens);
    assert_eq!(go(Mode::Span, &nine[..8], &l).unwrap().len(), 8);
    let two = Limits {
        max_screens: 2,
        ..l
    };
    assert_eq!(
        go(Mode::Fill, &nine[..3], &two).unwrap_err(),
        Error::Screens
    );
    assert_eq!(go(Mode::Fill, &nine[..2], &two).unwrap().len(), 2);
    // A huge cap does not make a list huge: nine screens are nine buffers.
    let open = Limits {
        max_screens: usize::MAX,
        ..l
    };
    assert_eq!(go(Mode::Fill, &nine, &open).unwrap().len(), 9);
    // A cap of 0 takes nothing.
    let none = Limits {
        max_screens: 0,
        ..l
    };
    assert_eq!(
        go(Mode::Fill, &nine[..1], &none).unwrap_err(),
        Error::Screens
    );
}

#[test]
fn screens_over_the_pixel_or_side_cap() {
    let l = Limits::default();
    // 1 << 26 pixels over all the screens, 16384 a side: refused before a pixel is made.
    for mode in MODES {
        assert_eq!(
            go(mode, &[s(0, 0, 16_384, 16_384, 120)], &l).unwrap_err(),
            Error::TooBig(Ceiling::Output),
            "{mode:?}"
        );
        assert_eq!(
            go(mode, &[s(0, 0, 16_385, 1, 120)], &l).unwrap_err(),
            Error::TooBig(Ceiling::Side)
        );
        // The scale counts: 8000 logical at 2.0 is 16000 physical, 8200 is not.
        assert!(go(mode, &[s(0, 0, 8_000, 1, 240)], &l).is_ok());
        assert_eq!(
            go(mode, &[s(0, 0, 8_200, 1, 240)], &l).unwrap_err(),
            Error::TooBig(Ceiling::Side)
        );
        assert_eq!(
            go(mode, &[s(0, 0, 1 << 20, 1 << 20, 1200)], &l).unwrap_err(),
            Error::TooBig(Ceiling::Side)
        );
    }
    // The cap is over the screens together.
    let tight = Limits {
        max_wallpaper: 199,
        ..l
    };
    assert_eq!(
        go(
            Mode::Fill,
            &[s(0, 0, 10, 10, 120), s(10, 0, 10, 10, 120)],
            &tight
        )
        .unwrap_err(),
        Error::TooBig(Ceiling::Output)
    );
    let exact = Limits {
        max_wallpaper: 200,
        ..l
    };
    assert!(
        go(
            Mode::Fill,
            &[s(0, 0, 10, 10, 120), s(10, 0, 10, 10, 120)],
            &exact
        )
        .is_ok()
    );
    let zero = Limits {
        max_wallpaper: 0,
        ..l
    };
    assert_eq!(
        go(Mode::Fill, &[s(0, 0, 1, 1, 120)], &zero).unwrap_err(),
        Error::TooBig(Ceiling::Output)
    );
    // A tiny scale still makes a pixel.
    let t = go(Mode::Fill, &[s(0, 0, 1, 1, 1)], &l).unwrap();
    assert_eq!((t[0].width, t[0].height), (1, 1));
}

#[test]
fn only_a_span_looks_at_overlap_and_a_mirror_is_one_screen_twice() {
    let l = Limits::default();
    let partial = [
        (s(0, 0, 10, 10, 120), s(5, 5, 10, 10, 120)),
        (s(0, 0, 10, 10, 120), s(9, 0, 10, 10, 120)),
        (s(0, 0, 10, 10, 120), s(2, 2, 3, 3, 240)),
        (s(-10, -10, 20, 20, 120), s(-1, -1, 2, 2, 120)),
        (s(-5, 0, 10, 10, 120), s(0, 0, 10, 10, 120)),
        (s(0, 0, 1 << 19, 1 << 19, 1), s(1 << 18, 1 << 18, 1, 1, 120)),
        // Same place, different size: not a mirror.
        (s(0, 0, 10, 10, 120), s(0, 0, 10, 12, 120)),
    ];
    for (a, b) in partial {
        // A span refuses them, in either order.
        assert_eq!(
            go(Mode::Span, &[a, b], &l).unwrap_err(),
            Error::Overlap,
            "{a:?} {b:?}"
        );
        assert_eq!(go(Mode::Span, &[b, a], &l).unwrap_err(), Error::Overlap);
        // The modes but Span look at no overlap (Tile uses a position only for its
        // phase).
        for mode in MODES.iter().filter(|m| **m != Mode::Span) {
            let t = go(*mode, &[a, b], &l).unwrap();
            assert_eq!(t.len(), 2, "{mode:?} {a:?} {b:?}");
        }
    }
    // A mirror (identical rectangles) is the same picture on two outputs, in
    // every mode, a span included (the scale and size may differ).
    for mode in MODES {
        let t = go(mode, &[s(0, 0, 10, 10, 120), s(0, 0, 10, 10, 240)], &l).unwrap();
        assert_eq!((t[0].width, t[1].width), (10, 20), "{mode:?}");
    }
    let t = go(
        Mode::Span,
        &[s(0, 0, 10, 10, 120), s(0, 0, 10, 10, 120)],
        &l,
    )
    .unwrap();
    assert_eq!(t[0], t[1]);
    // Touching edges, negative places and corners are not overlap: all Ok.
    for mode in MODES {
        for (a, b) in [
            (s(0, 0, 10, 10, 120), s(10, 0, 10, 10, 120)),
            (s(0, 0, 10, 10, 120), s(0, 10, 10, 10, 120)),
            (s(-10, 0, 10, 10, 120), s(0, 0, 10, 10, 120)),
            (s(0, 0, 10, 10, 120), s(10, 10, 5, 5, 120)),
            (
                s(-1 << 20, -1 << 20, 100, 100, 120),
                s(1 << 20, 1 << 20, 100, 100, 120),
            ),
        ] {
            let r = go(mode, &[a, b], &l);
            assert_eq!(r.map(|t| t.len()), Ok(2), "{mode:?} {a:?} {b:?}");
        }
    }
}

#[test]
fn a_span_across_the_whole_range_of_places_does_not_overflow() {
    let l = Limits::default();
    // 2 million logical px of desk between two small screens.
    let a = s(-(1 << 20), -(1 << 20), 64, 48, 120);
    let b = s((1 << 20) - 64, (1 << 20) - 48, 64, 48, 120);
    let t = go(Mode::Span, &[a, b], &l).unwrap();
    assert_eq!((t[0].width, t[1].width), (64, 64));
    // A screen of the largest logical size at the smallest scale.
    let big = s(0, 0, 1 << 19, 1 << 19, 1);
    assert!(go(Mode::Span, &[big], &l).is_ok());
    assert!(go(Mode::Fill, &[big], &l).is_ok());
}

#[test]
fn a_picture_one_pixel_wide_stretched_to_8k() {
    let l = Limits::default();
    // 1 x 3: red, green, blue. 7680 x 4320 is 33 million pixels (133 MB).
    let p = [250u8, 0, 0, 255, 0, 250, 0, 255, 0, 0, 250, 255];
    let src = Source {
        width: 1,
        height: 3,
        rgba: &p,
    };
    for mode in [Mode::Stretch, Mode::Fill] {
        let t = wallpaper(&src, None, None, mode, &[s(0, 0, 7_680, 4_320, 120)], &l).unwrap();
        let t = &t[0];
        assert_eq!((t.width, t.height), (7_680, 4_320));
        let at = |x: usize, y: usize| {
            let i = (y * 7_680 + x) * 4;
            [t.rgba[i], t.rgba[i + 1], t.rgba[i + 2], t.rgba[i + 3]]
        };
        // Every column alike, rows from red through green to blue.
        for y in [0usize, 700, 2_160, 3_600, 4_319] {
            assert_eq!(at(0, y), at(7_679, y), "{mode:?} row {y}");
            assert_eq!(at(0, y), at(3_840, y));
        }
        if mode == Mode::Stretch {
            assert!(at(0, 0)[0] > 240 && at(0, 0)[2] < 10);
            assert!(at(0, 2_160)[1] > 240);
            assert!(at(0, 4_319)[2] > 240 && at(0, 4_319)[0] < 10);
        }
        assert!(t.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    }
    // And the thin picture in the other modes on a smaller screen.
    for mode in MODES {
        let t = wallpaper(&src, None, None, mode, &[s(0, 0, 640, 360, 120)], &l).unwrap();
        assert_eq!(t[0].rgba.len(), 640 * 360 * 4);
    }
    // 16384 x 1 and 1 x 16384 onto an 8K screen: the aspect is 16384 to 1.
    for (w, h) in [(16_384u32, 1u32), (1, 16_384)] {
        let p = vec![200u8; (w * h * 4) as usize];
        let src = Source {
            width: w,
            height: h,
            rgba: &p,
        };
        for mode in MODES {
            let t = wallpaper(&src, None, None, mode, &[s(0, 0, 1_920, 1_080, 120)], &l).unwrap();
            assert_eq!(t[0].rgba.len(), 1_920 * 1_080 * 4);
        }
    }
}

#[test]
fn the_picture_is_checked_as_a_thumbnails_is() {
    let l = Limits::default();
    let screens = [s(0, 0, 8, 8, 120)];
    let p = [0u8; 16];
    let go = |w, h, buf: &[u8], l: &Limits| {
        wallpaper(
            &Source {
                width: w,
                height: h,
                rgba: buf,
            },
            None,
            None,
            Mode::Fill,
            &screens,
            l,
        )
        .map(|_| ())
    };
    assert_eq!(go(0, 4, &p, &l), Err(Error::Dimensions));
    assert_eq!(go(4, 0, &p, &l), Err(Error::Dimensions));
    assert_eq!(go(2, 2, &p[..15], &l), Err(Error::Buffer));
    assert_eq!(go(2, 2, &[], &l), Err(Error::Buffer));
    assert_eq!(
        go(u32::MAX, u32::MAX, &[], &l),
        Err(Error::TooBig(Ceiling::Side))
    );
    assert_eq!(
        go(2, 2, &p, &Limits { max_side: 1, ..l }),
        Err(Error::TooBig(Ceiling::Side))
    );
    assert_eq!(
        go(2, 2, &p, &Limits { max_pixels: 3, ..l }),
        Err(Error::TooBig(Ceiling::Pixels))
    );
    assert!(go(2, 2, &p, &l).is_ok());
}

/// Every mode on awkward places and sizes: an answer, never a panic, and the
/// buffers are the sizes the screens say.
#[test]
fn a_sweep_of_modes_pictures_and_screens() {
    let l = Limits::default();
    let layouts: [&[Screen]; 5] = [
        &[s(0, 0, 1, 1, 120)],
        &[s(0, 0, 3, 7, 150), s(3, 0, 5, 2, 360)],
        &[
            s(-100, -50, 40, 30, 120),
            s(-60, -50, 9, 9, 30),
            s(0, 0, 1, 80, 1200),
        ],
        &[s(0, 0, 17, 5, 1), s(0, 5, 1, 1, 1)],
        &[
            s(-5, 3, 11, 13, 175),
            s(6, -1, 2, 2, 240),
            s(100, 100, 7, 7, 120),
        ],
    ];
    for (w, h) in [(1u32, 1u32), (2, 1), (1, 7), (5, 3), (13, 2), (32, 32)] {
        let p = pic(w, h);
        let src = Source {
            width: w,
            height: h,
            rgba: &p,
        };
        for mode in MODES {
            for screens in layouts {
                for o in [
                    None,
                    kaithumb::Orientation::from_code(6),
                    kaithumb::Orientation::from_code(5),
                ] {
                    let t = wallpaper(&src, o, None, mode, screens, &l)
                        .unwrap_or_else(|e| panic!("{w}x{h} {mode:?} {screens:?}: {e}"));
                    assert_eq!(t.len(), screens.len());
                    for (t, sc) in t.iter().zip(screens) {
                        let pw = (i64::from(sc.w) * i64::from(sc.scale) / 120).max(1) as u32;
                        let ph = (i64::from(sc.h) * i64::from(sc.scale) / 120).max(1) as u32;
                        assert_eq!((t.width, t.height), (pw, ph));
                        assert_eq!(t.rgba.len(), (pw * ph * 4) as usize);
                    }
                }
            }
        }
    }
}

#[test]
fn a_physical_size_of_zero_and_totals_past_a_u64_are_refused() {
    let l = Limits::default();
    for mode in MODES {
        let ok = s(0, 0, 8, 8, 120);
        assert_eq!(
            go(mode, &[Screen { pw: 0, ..ok }], &l).unwrap_err(),
            Error::Screen,
            "{mode:?} pw 0"
        );
        assert_eq!(
            go(mode, &[Screen { ph: 0, ..ok }], &l).unwrap_err(),
            Error::Screen,
            "{mode:?} ph 0"
        );
        assert_eq!(
            go(mode, &[ok, Screen { pw: 0, ph: 0, ..ok }], &l).unwrap_err(),
            Error::Screen
        );
        // Raised ceilings and two screens of u32::MAX a side: the total is past a
        // u64 and is refused, not wrapped, before anything is made.
        let wild = Limits {
            max_side: u32::MAX,
            max_wallpaper: u64::MAX,
            ..l
        };
        let huge = Screen {
            pw: u32::MAX,
            ph: u32::MAX,
            ..ok
        };
        assert_eq!(
            go(mode, &[huge, Screen { x: 8, ..huge }], &wild).unwrap_err(),
            Error::TooBig(Ceiling::Output),
            "{mode:?}"
        );
        // One of them alone fits a u64 and not a usize allocation: refused too,
        // never a panic on `* 4`.
        let r = go(mode, &[huge], &wild);
        assert_eq!(
            r.unwrap_err(),
            Error::TooBig(Ceiling::Output),
            "{mode:?} alone"
        );
    }
}
