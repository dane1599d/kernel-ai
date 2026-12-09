//! The picker, the crop, the PNG and the names, on ordinary input.

use kaishot::frame::{Frame, crop, png};
use kaishot::name::{file_name, free_name};
use kaishot::{Event, Mode, Picker, Rect, Step};

const SCREEN: (u32, u32) = (1920, 1080);

fn r(x: i32, y: i32, w: u32, h: u32) -> Rect {
    Rect { x, y, w, h }
}

fn drag(p: &mut Picker, a: (i32, i32), b: (i32, i32)) -> Step {
    p.event(Event::Down(a.0, a.1));
    p.event(Event::Move(b.0, b.1));
    p.event(Event::Up(b.0, b.1))
}

#[test]
fn a_drag_is_the_same_rectangle_in_every_direction() {
    let want = Step::Done(r(100, 200, 301, 51));
    for (a, b) in [
        ((100, 200), (400, 250)),
        ((400, 250), (100, 200)),
        ((400, 200), (100, 250)),
        ((100, 250), (400, 200)),
    ] {
        let mut p = Picker::new(SCREEN, Mode::Region, &[]).unwrap();
        assert_eq!(drag(&mut p, a, b), want, "{a:?} {b:?}");
    }
}

#[test]
fn a_drag_shows_its_outline_and_esc_cancels_it() {
    let mut p = Picker::new(SCREEN, Mode::Region, &[]).unwrap();
    assert_eq!(p.event(Event::Move(5, 5)), Step::Idle);
    p.event(Event::Down(10, 10));
    assert_eq!(
        p.event(Event::Move(30, 50)),
        Step::Preview(r(10, 10, 21, 41))
    );
    assert_eq!(p.event(Event::Esc), Step::Cancelled);
    // Over: nothing more is taken, and nothing is said twice.
    assert_eq!(p.event(Event::Up(30, 50)), Step::Idle);
    assert_eq!(p.event(Event::Down(0, 0)), Step::Idle);
    assert_eq!(p.event(Event::Esc), Step::Idle);
}

#[test]
fn the_topmost_window_wins_and_the_last_in_the_list_is_on_top() {
    let w = [r(0, 0, 800, 600), r(100, 100, 300, 300), r(2000, 0, 50, 50)];
    let mut p = Picker::new(SCREEN, Mode::Window, &w).unwrap();
    assert_eq!(p.event(Event::Move(150, 150)), Step::Preview(w[1]));
    assert_eq!(p.event(Event::Move(50, 50)), Step::Preview(w[0]));
    // Off every window, and a window off the screen is never hit.
    assert_eq!(p.event(Event::Move(1000, 900)), Step::Idle);
    assert_eq!(p.event(Event::Move(2010, 10)), Step::Idle);
    assert_eq!(p.event(Event::Down(1000, 900)), Step::Idle);
    assert_eq!(p.event(Event::Down(150, 150)), Step::Done(w[1]));
}

#[test]
fn a_window_half_off_the_screen_is_cut_to_it() {
    let w = [r(-100, -50, 300, 200), r(1900, 1000, 100, 100)];
    let mut p = Picker::new(SCREEN, Mode::Window, &w).unwrap();
    assert_eq!(
        p.event(Event::Move(10, 10)),
        Step::Preview(r(0, 0, 200, 150))
    );
    assert_eq!(
        p.event(Event::Down(1910, 1010)),
        Step::Done(r(1900, 1000, 20, 80))
    );
}

#[test]
fn screen_mode_takes_the_whole_screen_on_a_click() {
    let mut p = Picker::new(SCREEN, Mode::Screen, &[]).unwrap();
    assert_eq!(
        p.event(Event::Move(3, 3)),
        Step::Preview(r(0, 0, 1920, 1080))
    );
    assert_eq!(p.event(Event::Down(3, 3)), Step::Done(r(0, 0, 1920, 1080)));
}

fn frame(w: u32, h: u32, stride: usize) -> Vec<u8> {
    let mut v = vec![0xEEu8; stride * (h as usize - 1) + w as usize * 4];
    for y in 0..h as usize {
        for x in 0..w as usize {
            let at = y * stride + x * 4;
            v[at..at + 4].copy_from_slice(&[x as u8, y as u8, (x ^ y) as u8, 255]);
        }
    }
    v
}

#[test]
fn a_crop_takes_the_right_pixels_across_a_padded_stride() {
    let px = frame(10, 8, 48);
    let f = Frame {
        width: 10,
        height: 8,
        stride: 48,
        rgba: &px,
    };
    let c = crop(&f, r(3, 2, 4, 3)).unwrap();
    assert_eq!(c.len(), 4 * 3 * 4);
    for y in 0..3 {
        for x in 0..4 {
            let at = (y * 4 + x) * 4;
            assert_eq!(
                &c[at..at + 4],
                &[(x + 3) as u8, (y + 2) as u8, ((x + 3) ^ (y + 2)) as u8, 255]
            );
        }
    }
    // The last row needs no padding, and the corner pixel is there.
    assert_eq!(crop(&f, r(9, 7, 1, 1)).unwrap(), [9, 7, 14, 255]);
}

#[test]
fn a_png_decodes_back_to_the_crop() {
    let px = frame(16, 16, 64);
    let f = Frame {
        width: 16,
        height: 16,
        stride: 64,
        rgba: &px,
    };
    let want = crop(&f, r(2, 3, 9, 7)).unwrap();
    let bytes = png(&f, r(2, 3, 9, 7)).unwrap();
    let img = kaimedia::decode(&bytes, &kaimedia::Limits::default()).unwrap();
    assert_eq!((img.width, img.height), (9, 7));
    assert_eq!(img.frames[0].rgba, want);
}

#[test]
fn names_follow_the_clock_and_the_zone() {
    assert_eq!(file_name(0, 0).unwrap(), "Screenshot 1970-01-01 000000.png");
    // 2026-12-08 22:15:00 UTC, in UTC and in +05:30 and -08:00.
    let t = 1_796_768_100;
    assert_eq!(file_name(t, 0).unwrap(), "Screenshot 2026-12-08 221500.png");
    assert_eq!(
        file_name(t, 330).unwrap(),
        "Screenshot 2026-12-09 034500.png"
    );
    assert_eq!(
        file_name(t, -480).unwrap(),
        "Screenshot 2026-12-08 141500.png"
    );
    // A leap day, and the end of 9999.
    assert_eq!(
        file_name(1_709_210_096, 0).unwrap(),
        "Screenshot 2024-02-29 123456.png"
    );
    assert_eq!(
        file_name(253_402_300_799, 0).unwrap(),
        "Screenshot 9999-12-31 235959.png"
    );
}

#[test]
fn a_taken_name_gets_a_number() {
    let t = 1_796_768_100;
    let base = file_name(t, 0).unwrap();
    assert_eq!(free_name(t, 0, |_| false).unwrap(), base);
    let two = free_name(t, 0, |n| n == base).unwrap();
    assert_eq!(two, "Screenshot 2026-12-08 221500 (2).png");
    let three = free_name(t, 0, |n| n == base || n == two).unwrap();
    assert_eq!(three, "Screenshot 2026-12-08 221500 (3).png");
    // Only the last is free.
    let last = "Screenshot 2026-12-08 221500 (99).png";
    assert_eq!(free_name(t, 0, |n| n != last).unwrap(), last);
}

#[test]
fn a_drag_reaches_the_last_column_and_row() {
    // A pointer clamps at 799 and 599 on an 800 x 600 screen.
    let mut p = Picker::new((800, 600), Mode::Region, &[]).unwrap();
    assert_eq!(
        drag(&mut p, (0, 0), (799, 599)),
        Step::Done(r(0, 0, 800, 600))
    );
    let mut p = Picker::new((800, 600), Mode::Region, &[]).unwrap();
    assert_eq!(
        drag(&mut p, (799, 599), (798, 598)),
        Step::Done(r(798, 598, 2, 2))
    );
    // A drag in one line is one pixel thick; a click is not a drag.
    let mut p = Picker::new((800, 600), Mode::Region, &[]).unwrap();
    assert_eq!(drag(&mut p, (5, 5), (5, 9)), Step::Done(r(5, 5, 1, 5)));
    let mut p = Picker::new((800, 600), Mode::Region, &[]).unwrap();
    assert_eq!(drag(&mut p, (5, 5), (5, 5)), Step::Empty);
}

#[test]
fn a_pick_is_reported_once() {
    let w = [r(0, 0, 100, 100)];
    let mut p = Picker::new(SCREEN, Mode::Window, &w).unwrap();
    assert_eq!(p.event(Event::Down(5, 5)), Step::Done(w[0]));
    for ev in [
        Event::Down(5, 5),
        Event::Move(5, 5),
        Event::Up(5, 5),
        Event::Esc,
    ] {
        assert_eq!(p.event(ev), Step::Idle);
    }
    let mut p = Picker::new(SCREEN, Mode::Screen, &[]).unwrap();
    assert!(matches!(p.event(Event::Down(1, 1)), Step::Done(_)));
    assert_eq!(p.event(Event::Down(1, 1)), Step::Idle);
}

#[test]
fn an_8k_screen_is_within_the_limits() {
    let l = kaishot::frame::LIMITS;
    assert!(7680u64 * 4320 <= l.max_pixels && 7680 <= l.max_side);
}
