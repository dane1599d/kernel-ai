//! Refused by name: never a panic, an overflow or an allocation by the input's
//! say-so.

use kaithumb::{Ceiling, Error, Limits, Orientation, Source, fit, thumbnail};

fn go(w: u32, h: u32, len: usize, b: (u32, u32), l: &Limits) -> Result<kaithumb::Thumb, Error> {
    let rgba = vec![200u8; len];
    thumbnail(
        &Source {
            width: w,
            height: h,
            rgba: &rgba,
        },
        None,
        None,
        b,
        l,
    )
}

#[test]
fn zero_and_huge_dimensions_are_refused() {
    let l = Limits::default();
    assert_eq!(go(0, 4, 0, (8, 8), &l), Err(Error::Dimensions));
    assert_eq!(go(4, 0, 0, (8, 8), &l), Err(Error::Dimensions));
    // Past the side ceiling before the buffer is looked at.
    let nothing = Source {
        width: u32::MAX,
        height: 1,
        rgba: &[],
    };
    assert_eq!(
        thumbnail(&nothing, None, None, (8, 8), &l),
        Err(Error::TooBig(Ceiling::Side))
    );
    let nothing = Source {
        width: u32::MAX,
        height: u32::MAX,
        rgba: &[],
    };
    assert_eq!(
        thumbnail(&nothing, None, None, (8, 8), &l),
        Err(Error::TooBig(Ceiling::Side))
    );
    // Sides within the ceiling, pixels past theirs.
    let tight = Limits {
        max_pixels: 100,
        ..l
    };
    assert_eq!(
        go(11, 10, 440, (8, 8), &tight),
        Err(Error::TooBig(Ceiling::Pixels))
    );
    assert!(go(10, 10, 400, (8, 8), &tight).is_ok());
    let wide = Source {
        width: 16_384,
        height: 16_384,
        rgba: &[],
    };
    assert_eq!(
        thumbnail(&wide, None, None, (8, 8), &l),
        Err(Error::TooBig(Ceiling::Pixels))
    );
}

#[test]
fn a_box_of_zero_is_refused() {
    let l = Limits::default();
    assert_eq!(go(2, 2, 16, (0, 8), &l), Err(Error::Box));
    assert_eq!(go(2, 2, 16, (8, 0), &l), Err(Error::Box));
    assert_eq!(go(2, 2, 16, (0, 0), &l), Err(Error::Box));
    assert_eq!(fit(2, 2, 0, 5), Err(Error::Box));
    assert_eq!(fit(0, 2, 5, 5), Err(Error::Dimensions));
}

#[test]
fn a_buffer_that_is_not_width_by_height_by_4_is_refused() {
    let l = Limits::default();
    for len in [0, 3, 4, 15, 17, 20, 1 << 20] {
        assert_eq!(go(2, 2, len, (8, 8), &l), Err(Error::Buffer), "{len}");
    }
    assert!(go(2, 2, 16, (8, 8), &l).is_ok());
}

#[test]
fn output_past_the_cap_is_refused_before_any_is_made() {
    let l = Limits {
        max_output: 100,
        ..Limits::default()
    };
    // The box is the picture's own size or more: nothing shrinks it.
    assert_eq!(
        go(11, 10, 440, (u32::MAX, u32::MAX), &l),
        Err(Error::TooBig(Ceiling::Output))
    );
    // A box that shrinks it under the cap is taken.
    assert!(go(11, 10, 440, (5, 5), &l).is_ok());
    // A huge box never enlarges: the output is the input's size at most.
    assert_eq!(fit(40, 30, u32::MAX, u32::MAX), Ok((40, 30)));
}

/// Every size from 1 to 9 on a side, every orientation, every box: the output
/// is the size `fit` says, inside the box, and the pixels are all there.
#[test]
fn small_pictures_and_boxes_never_panic() {
    let l = Limits::default();
    for code in 1..=8 {
        let o = Orientation::from_code(code);
        for w in 1..=9u32 {
            for h in 1..=9u32 {
                let px: Vec<u8> = (0..w * h * 4).map(|i| (i * 37 % 251) as u8).collect();
                let s = Source {
                    width: w,
                    height: h,
                    rgba: &px,
                };
                for bw in 1..=10u32 {
                    for bh in [1u32, 2, 3, 7, 12] {
                        let t = thumbnail(&s, o, None, (bw, bh), &l).unwrap();
                        assert!(t.width >= 1 && t.width <= bw && t.height >= 1 && t.height <= bh);
                        assert_eq!(t.rgba.len(), (t.width * t.height * 4) as usize);
                    }
                }
            }
        }
    }
}

/// An extreme aspect and a big flat picture reduce to the right size, and a
/// pure colour comes back as itself.
#[test]
fn extreme_shapes_reduce_and_keep_a_flat_colour() {
    let l = Limits::default();
    let flat =
        |w: u32, h: u32| -> Vec<u8> { (0..w * h).flat_map(|_| [10, 120, 250, 255]).collect() };
    for (w, h, b, want) in [
        (16_384u32, 1u32, (64u32, 64u32), (64u32, 1u32)),
        (1, 16_384, (64, 64), (1, 64)),
        (4000, 3000, (160, 160), (160, 120)),
    ] {
        let px = flat(w, h);
        let s = Source {
            width: w,
            height: h,
            rgba: &px,
        };
        let t = thumbnail(&s, None, None, b, &l).unwrap();
        assert_eq!((t.width, t.height), want);
        for p in t.rgba.chunks(4) {
            assert_eq!(p, [10, 120, 250, 255]);
        }
    }
}

/// Limits raised to mean "no limit" do not make the size arithmetic wrap: the
/// buffer cannot be what the sides say.
#[test]
fn raised_limits_cannot_wrap_the_buffer_check() {
    let open = Limits {
        max_side: u32::MAX,
        max_pixels: u64::MAX,
        max_output: u64::MAX,
        max_screens: usize::MAX,
        max_wallpaper: u64::MAX,
    };
    for (w, h) in [(1u32 << 31, 1u32 << 31), (u32::MAX, u32::MAX), (1 << 31, 2)] {
        let s = Source {
            width: w,
            height: h,
            rgba: &[],
        };
        assert_eq!(
            thumbnail(&s, None, None, (8, 8), &open),
            Err(Error::Buffer),
            "{w}x{h}"
        );
    }
}
