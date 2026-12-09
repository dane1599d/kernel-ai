//! Refused by name; never a panic, an overflow or an allocation by the
//! caller's say-so.

use kaishot::frame::{Frame, crop, png};
use kaishot::name::{file_name, free_name};
use kaishot::{Error, Event, Mode, Picker, Rect, Step};

const SCREEN: (u32, u32) = (800, 600);

fn r(x: i32, y: i32, w: u32, h: u32) -> Rect {
    Rect { x, y, w, h }
}

fn region() -> Picker<'static> {
    Picker::new(SCREEN, Mode::Region, &[]).unwrap()
}

fn drag(p: &mut Picker, a: (i32, i32), b: (i32, i32)) -> Step {
    p.event(Event::Down(a.0, a.1));
    p.event(Event::Up(b.0, b.1))
}

#[test]
fn a_drag_of_no_distance_is_empty_and_the_picker_goes_on() {
    let mut p = region();
    assert_eq!(drag(&mut p, (10, 10), (10, 10)), Step::Empty);
    assert_eq!(
        drag(&mut p, (10, 10), (20, 20)),
        Step::Done(r(10, 10, 11, 11))
    );
}

#[test]
fn a_drag_past_the_screen_is_cut_to_it_or_empty() {
    let mut p = region();
    assert_eq!(
        drag(&mut p, (-50, -50), (5000, 5000)),
        Step::Done(r(0, 0, 800, 600))
    );
    let mut p = region();
    assert_eq!(
        drag(&mut p, (i32::MIN, i32::MAX), (700, 100)),
        Step::Done(r(0, 100, 701, 500))
    );
    // Wholly off one side: no area left.
    for (a, b) in [
        ((-100, 10), (-10, 90)),
        ((900, 10), (1200, 90)),
        ((10, 700), (90, 9000)),
        ((i32::MAX, i32::MAX), (i32::MIN, i32::MIN + 1)),
    ] {
        let mut p = region();
        let got = drag(&mut p, a, b);
        assert!(matches!(got, Step::Empty | Step::Done(_)), "{got:?}");
        // The last one spans the whole screen both ways, the others miss it.
        assert_eq!(got == Step::Empty, a.0 != i32::MAX, "{got:?}");
        if let Step::Done(d) = got {
            assert!(d.x >= 0 && d.y >= 0 && d.x as u32 + d.w <= 800 && d.y as u32 + d.h <= 600);
        }
    }
    let mut p = region();
    assert_eq!(drag(&mut p, (-100, 10), (-10, 90)), Step::Empty);
    assert_eq!(drag(&mut p, (900, 10), (1200, 90)), Step::Empty);
    assert_eq!(drag(&mut p, (10, 600), (90, 9000)), Step::Empty);
    // A corner on the last pixel is on the screen; one past it is not.
    assert_eq!(drag(&mut p, (799, 599), (799, 599)), Step::Empty);
    assert_eq!(drag(&mut p, (800, 600), (900, 700)), Step::Empty);
}

#[test]
fn a_negative_drag_is_the_positive_one() {
    let mut p = region();
    assert_eq!(
        drag(&mut p, (300, 400), (100, 100)),
        Step::Done(r(100, 100, 201, 301))
    );
}

#[test]
fn events_out_of_order_do_nothing() {
    let mut p = region();
    assert_eq!(p.event(Event::Up(10, 10)), Step::Idle);
    assert_eq!(p.event(Event::Move(10, 10)), Step::Idle);
    let mut p = Picker::new(SCREEN, Mode::Window, &[]).unwrap();
    assert_eq!(p.event(Event::Down(10, 10)), Step::Idle);
    assert_eq!(p.event(Event::Up(10, 10)), Step::Idle);
    assert_eq!(p.event(Event::Esc), Step::Cancelled);
}

#[test]
fn windows_outside_the_screen_or_with_no_area_are_never_picked() {
    let w = [
        r(0, 0, 0, 100),
        r(0, 0, 100, 0),
        r(800, 0, 100, 100),
        r(-200, 0, 200, 100),
        r(i32::MAX, i32::MAX, u32::MAX, u32::MAX),
        r(i32::MIN, i32::MIN, u32::MAX, u32::MAX),
    ];
    let mut p = Picker::new(SCREEN, Mode::Window, &w).unwrap();
    for (x, y) in [(0, 0), (799, 0), (-1, 0), (50, 50), (i32::MAX, i32::MAX)] {
        let s = p.event(Event::Move(x, y));
        // The huge windows are cut to the screen; their sums do not wrap.
        if let Step::Preview(c) = s {
            assert!(c.w <= 800 && c.h <= 600, "{c:?}");
        }
    }
}

#[test]
fn a_screen_of_no_area_or_too_big_is_refused() {
    assert_eq!(
        Picker::new((0, 5), Mode::Region, &[]).err(),
        Some(Error::Empty)
    );
    assert_eq!(
        Picker::new((5, 0), Mode::Screen, &[]).err(),
        Some(Error::Empty)
    );
    assert_eq!(
        Picker::new((u32::MAX, 5), Mode::Region, &[]).err(),
        Some(Error::TooBig)
    );
}

#[test]
fn a_frame_that_is_not_what_it_says_is_refused() {
    let px = vec![0u8; 10 * 4 * 5];
    let ok = Frame {
        width: 10,
        height: 5,
        stride: 40,
        rgba: &px,
    };
    assert!(crop(&ok, r(0, 0, 10, 5)).is_ok());
    // A stride under the row.
    let f = Frame { stride: 39, ..ok };
    assert_eq!(crop(&f, r(0, 0, 1, 1)), Err(Error::Stride));
    let f = Frame { stride: 0, ..ok };
    assert_eq!(crop(&f, r(0, 0, 1, 1)), Err(Error::Stride));
    // A buffer one byte short, and the sums that would wrap.
    let f = Frame {
        rgba: &px[..px.len() - 1],
        ..ok
    };
    assert_eq!(crop(&f, r(0, 0, 1, 1)), Err(Error::Short));
    let f = Frame {
        stride: usize::MAX,
        ..ok
    };
    assert_eq!(crop(&f, r(0, 0, 1, 1)), Err(Error::Short));
    let f = Frame {
        width: u32::MAX,
        height: u32::MAX,
        stride: usize::MAX,
        rgba: &px,
    };
    assert!(crop(&f, r(0, 0, 1, 1)).is_err());
    let f = Frame { width: 0, ..ok };
    assert_eq!(crop(&f, r(0, 0, 1, 1)), Err(Error::Empty));
    let f = Frame { height: 0, ..ok };
    assert_eq!(png(&f, r(0, 0, 1, 1)), Err(Error::Empty));
}

#[test]
fn a_rectangle_outside_the_frame_is_refused() {
    let px = vec![0u8; 10 * 4 * 5];
    let f = Frame {
        width: 10,
        height: 5,
        stride: 40,
        rgba: &px,
    };
    for rc in [
        r(-1, 0, 2, 2),
        r(0, -1, 2, 2),
        r(9, 0, 2, 1),
        r(0, 4, 1, 2),
        r(10, 0, 1, 1),
        r(0, 0, u32::MAX, 1),
        r(i32::MAX, i32::MAX, u32::MAX, u32::MAX),
    ] {
        assert_eq!(crop(&f, rc), Err(Error::Outside), "{rc:?}");
    }
    assert_eq!(crop(&f, r(0, 0, 0, 3)), Err(Error::Empty));
    assert_eq!(crop(&f, r(0, 0, 3, 0)), Err(Error::Empty));
}

#[test]
fn times_without_a_name_are_refused() {
    assert_eq!(file_name(-1, 0), Err(Error::Time));
    assert_eq!(file_name(i64::MIN, 0), Err(Error::Time));
    assert_eq!(file_name(i64::MAX, 0), Err(Error::Time));
    assert_eq!(file_name(253_402_300_800, 0), Err(Error::Time));
    assert_eq!(file_name(0, -1), Err(Error::Time));
    assert!(file_name(86_400, -1).is_ok());
    for off in [1440, -1440, i32::MAX, i32::MIN] {
        assert_eq!(file_name(1_000_000, off), Err(Error::Time), "{off}");
    }
    assert!(file_name(1_000_000, 1439).is_ok());
}

#[test]
fn a_hundred_collisions_are_refused_and_asked_about_only_99_times() {
    let mut asked = 0;
    let got = free_name(1_700_000_000, 0, |_| {
        asked += 1;
        true
    });
    assert_eq!(got, Err(Error::Taken));
    assert_eq!(asked, 99);
    // 98 taken: the last number is the one that is free.
    let mut seen = Vec::new();
    let got = free_name(1_700_000_000, 0, |n| {
        seen.push(n.to_string());
        seen.len() < 99
    })
    .unwrap();
    assert!(got.ends_with(" (99).png"), "{got}");
    assert_eq!(seen[0], "Screenshot 2023-11-14 221320.png");
    assert_eq!(seen[1], "Screenshot 2023-11-14 221320 (2).png");
}

#[test]
fn a_picture_past_the_limits_is_refused_before_the_copy() {
    // The frame is a few bytes: the sizes are checked before it is looked at.
    let px = [0u8; 16];
    let f = Frame {
        width: 2,
        height: 2,
        stride: 8,
        rgba: &px,
    };
    for rc in [
        r(0, 0, 16_385, 1),
        r(0, 0, 1, 16_385),
        r(0, 0, 8192, 5000),
        r(0, 0, u32::MAX, u32::MAX),
    ] {
        assert_eq!(png(&f, rc), Err(Error::TooBig), "{rc:?}");
    }
    // Inside the limits, a rectangle outside the frame is still refused.
    assert_eq!(png(&f, r(0, 0, 7680, 4320)), Err(Error::Outside));
}
