//! The arrangement is no_std without alloc: building, snapping, removing,
//! moving a pointer and rehoming a window ask the allocator for nothing.

use deskgeom::screens::{Pointer, Screens, Spec};
use deskgeom::{Point, Rect};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;
thread_local! {
    static CALLS: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        CALLS.with(|c| c.set(c.get() + 1));
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        CALLS.with(|c| c.set(c.get() + 1));
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

#[test]
fn nothing_here_allocates() {
    // Inputs first: only the arrangement's own work is counted.
    let specs: [Spec; 8] = std::array::from_fn(|i| Spec {
        id: i as u32,
        width: 1920 + 100 * i as u32,
        height: 1080,
        width_mm: 0,
        at: Point {
            x: (i as i32 - 4) * 1000,
            y: 37 * i as i32,
        },
    });
    CALLS.with(|c| c.set(0));
    let mut s = Screens::new(&specs, 3).unwrap();
    let mut p = Pointer {
        screen: 3,
        x: 10,
        y: 10,
    };
    for i in 0..100_000i32 {
        p = s.move_by(p, (i % 61) - 30, (i % 43) - 21);
    }
    let w = s.rehome(Rect::new(0, 0, 1920, 1080), Rect::new(50, 60, 700, 500));
    assert!(w.w > 0);
    for id in [0, 5, 3, 7, 1, 2] {
        s.remove(id).unwrap();
    }
    assert_eq!(s.screens().len(), 2);
    assert_eq!(CALLS.with(Cell::get), 0);
}
