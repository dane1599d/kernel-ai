//! Memory follows the output, not the input: a counting allocator totals every
//! byte the running thread asks for.

use kaithumb::{Limits, Source, thumbnail};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;
thread_local! {
    /// Bytes this thread holds now, and the most it has held since reset.
    static LIVE: Cell<usize> = const { Cell::new(0) };
    static PEAK: Cell<usize> = const { Cell::new(0) };
}

fn grow(n: usize) {
    LIVE.with(|l| l.set(l.get() + n));
    PEAK.with(|p| p.set(p.get().max(LIVE.with(Cell::get))));
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        grow(l.size());
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.with(|v| v.set(v.get().saturating_sub(l.size())));
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        LIVE.with(|v| v.set(v.get().saturating_sub(l.size())));
        grow(n);
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

#[test]
fn a_big_picture_holds_its_thumbnail_and_a_few_rows_at_most() {
    let (w, h) = (4096u32, 3072u32);
    let px = vec![90u8; (w * h * 4) as usize];
    let s = Source {
        width: w,
        height: h,
        rgba: &px,
    };
    let (live, _) = (
        LIVE.with(Cell::get),
        PEAK.with(|p| p.set(LIVE.with(Cell::get))),
    );
    // Turned a quarter: the source is read through the turn, never copied.
    let t = thumbnail(
        &s,
        kaithumb::Orientation::from_code(6),
        None,
        (200, 200),
        &Limits::default(),
    )
    .unwrap();
    let peak = PEAK.with(Cell::get) - live;
    assert_eq!((t.width, t.height), (150, 200));
    // The output is 120 KB; a box row is at most 2 x 150 pixels of 16 bytes,
    // and two are kept. Keeping every row (200 of them) would pass 1 MB.
    assert!(peak < t.rgba.len() + 64 * 1024, "{peak}");
    // A thin strip: rows follow the output, not the 16384 columns.
    let strip = vec![50u8; 16_384 * 4];
    let s = Source {
        width: 16_384,
        height: 1,
        rgba: &strip,
    };
    let live = LIVE.with(Cell::get);
    PEAK.with(|p| p.set(live));
    let t = thumbnail(&s, None, None, (64, 64), &Limits::default()).unwrap();
    let peak = PEAK.with(Cell::get) - live;
    assert!(peak < t.rgba.len() + 16 * 1024, "{peak}");
}
