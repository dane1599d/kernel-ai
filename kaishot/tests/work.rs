//! Memory and time follow the picked rectangle, not the screen or the stride.

use kaishot::frame::{Frame, crop};
use kaishot::{Event, Mode, Picker, Rect};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;
thread_local! {
    /// Bytes this thread asked for since the last reset.
    static ASKED: Cell<usize> = const { Cell::new(0) };
    static CALLS: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ASKED.with(|a| a.set(a.get() + l.size()));
        CALLS.with(|c| c.set(c.get() + 1));
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        ASKED.with(|a| a.set(a.get() + n));
        CALLS.with(|c| c.set(c.get() + 1));
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

#[test]
fn a_crop_asks_for_its_own_size_once_whatever_the_screen() {
    let (w, h, stride) = (3840u32, 2160u32, 3840 * 4 + 256);
    let px = vec![7u8; stride * (h as usize - 1) + w as usize * 4];
    let f = Frame {
        width: w,
        height: h,
        stride,
        rgba: &px,
    };
    for (cw, ch) in [(1u32, 1u32), (100, 50), (1000, 700)] {
        ASKED.with(|a| a.set(0));
        CALLS.with(|c| c.set(0));
        let c = crop(
            &f,
            Rect {
                x: 40,
                y: 30,
                w: cw,
                h: ch,
            },
        )
        .unwrap();
        assert_eq!(c.len(), cw as usize * ch as usize * 4);
        assert_eq!(ASKED.with(Cell::get), c.len(), "{cw}x{ch}");
        assert_eq!(CALLS.with(Cell::get), 1);
    }
}

#[test]
fn a_refused_crop_asks_for_nothing() {
    let px = vec![0u8; 16];
    let f = Frame {
        width: 2,
        height: 2,
        stride: 8,
        rgba: &px,
    };
    ASKED.with(|a| a.set(0));
    for rc in [
        Rect {
            x: 0,
            y: 0,
            w: 3,
            h: 1,
        },
        Rect {
            x: -1,
            y: 0,
            w: 1,
            h: 1,
        },
        Rect {
            x: 0,
            y: 0,
            w: u32::MAX,
            h: u32::MAX,
        },
    ] {
        assert!(crop(&f, rc).is_err());
    }
    // Too big for a PNG: refused before the copy, though the frame has the room.
    assert!(
        kaishot::frame::png(
            &f,
            Rect {
                x: 0,
                y: 0,
                w: u32::MAX,
                h: 2
            }
        )
        .is_err()
    );
    let short = Frame {
        rgba: &px[..7],
        ..f
    };
    assert!(
        crop(
            &short,
            Rect {
                x: 0,
                y: 0,
                w: 1,
                h: 1
            }
        )
        .is_err()
    );
    assert_eq!(ASKED.with(Cell::get), 0);
}

#[test]
fn the_picker_never_allocates() {
    let windows: Vec<Rect> = (0..200)
        .map(|i| Rect {
            x: i * 5,
            y: i * 3,
            w: 400,
            h: 300,
        })
        .collect();
    let mut p = Picker::new((1920, 1080), Mode::Window, &windows).unwrap();
    ASKED.with(|a| a.set(0));
    for i in 0..2000 {
        p.event(Event::Move(i % 1920, i % 1080));
    }
    let mut q = Picker::new((1920, 1080), Mode::Region, &[]).unwrap();
    q.event(Event::Down(5, 5));
    for i in 0..2000 {
        q.event(Event::Move(i, i));
    }
    q.event(Event::Up(900, 900));
    assert_eq!(ASKED.with(Cell::get), 0);
}
