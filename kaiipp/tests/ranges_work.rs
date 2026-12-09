//! What reading a page range costs, per thread.

use kaiipp::ranges::{MAX_TEXT, PageRanges, RangeError};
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

fn counted<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let before = ASKED.with(Cell::get);
    let out = f();
    (out, ASKED.with(Cell::get) - before)
}

#[test]
fn text_refused_by_its_size_or_its_document_costs_nothing() {
    let long = "1,".repeat(MAX_TEXT);
    let mega = "9".repeat(1 << 20);
    for t in [&long, &mega] {
        let (r, asked) = counted(|| PageRanges::parse(t, 10));
        assert_eq!(r, Err(RangeError::TooLong));
        assert_eq!(asked, 0);
    }
    let (r, asked) = counted(|| PageRanges::parse("1-3", 0));
    assert_eq!(r, Err(RangeError::NoPages));
    assert_eq!(asked, 0);
    let (r, asked) = counted(|| PageRanges::parse("   ", 5));
    assert_eq!(r, Err(RangeError::Empty));
    assert_eq!(asked, 0);
}

#[test]
fn the_worst_accepted_text_is_bounded() {
    // A hundred parts: the list of parts and the list merged, nothing more.
    let text = (1..=100)
        .map(|i| (i * 2).to_string())
        .collect::<Vec<_>>()
        .join(",");
    let (r, asked) = counted(|| PageRanges::parse(&text, 1000));
    assert_eq!(r.unwrap().ranges().len(), 100);
    // 100 ranges of 8 bytes, twice, with growth.
    assert!(asked <= 4 * 2 * 8 * 100, "{asked}");
    // A bad part in the middle stops there.
    let (r, asked) = counted(|| PageRanges::parse("1,2,3,x,5,6", 10));
    assert_eq!(r, Err(RangeError::BadNumber));
    assert!(asked <= 8 * 16, "{asked}");
}
