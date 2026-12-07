//! Memory follows the output, not the input: a counting allocator totals every
//! byte the running thread asks for.

use kaithumb::{Limits, Source, thumbnail};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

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
        ASKED.with(|a| a.set(a.get() + n.saturating_sub(l.size())));
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

#[test]
fn a_big_picture_costs_its_thumbnail_and_a_few_rows() {
    let (w, h) = (4096u32, 3072u32);
    let px = vec![90u8; (w * h * 4) as usize];
    let s = Source {
        width: w,
        height: h,
        rgba: &px,
    };
    let before = ASKED.with(Cell::get);
    // Turned a quarter: the source is read through the turn, never copied.
    let t = thumbnail(
        &s,
        kaithumb::Orientation::from_code(6),
        None,
        (200, 200),
        &Limits::default(),
    )
    .unwrap();
    let asked = ASKED.with(Cell::get) - before;
    assert_eq!((t.width, t.height), (150, 200));
    // The output is 120 KB; rows are a few KB each.
    assert!(asked < 1 << 20, "{asked}");
}
