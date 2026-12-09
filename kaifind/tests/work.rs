//! Memory follows the query and the matches, never the page.

use kaifind::Finder;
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
        ASKED.with(|a| a.set(a.get() + n));
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

fn asked(f: impl FnOnce()) -> usize {
    ASKED.with(|a| a.set(0));
    f();
    ASKED.with(Cell::get)
}

#[test]
fn a_big_page_with_no_match_asks_for_the_query_only() {
    let page = "lorem ipsum ".repeat(1 << 20); // 12 MB
    let runs = [page.as_str()];
    let mut f = Finder::new();
    let small = asked(|| f.find(&runs, "zzz").unwrap());
    let long = asked(|| f.find(&runs, &"q".repeat(200)).unwrap());
    // The query's tables and ring: a few KB, not a function of the page.
    assert!(small < 4096, "{small}");
    assert!(long < 16 * 1024, "{long}");
    let mut g = Finder::new();
    let tiny = asked(|| g.find(&["lorem"], "zzz").unwrap());
    assert_eq!(tiny, small);
}

#[test]
fn many_matches_ask_for_at_most_the_capped_list() {
    let page = "a ".repeat(500_000);
    let mut f = Finder::new();
    let n = asked(|| f.find(&[&page], "a").unwrap());
    // 1000 matches of 48 bytes, grown by doubling, and up to 4096 candidates.
    assert!(n < 400 * 1024, "{n}");
    assert_eq!(f.matches().len(), 1000);
    // Refining reads the candidates, not the page: and asks no more than that.
    let m = asked(|| f.find(&[&page], "a ").unwrap());
    assert!(m < 400 * 1024, "{m}");
    // Navigation asks for nothing.
    assert_eq!(
        asked(|| {
            for _ in 0..5000 {
                f.next_match();
                f.prev_match();
                f.prev_match();
            }
            let _ = f.count();
        }),
        0
    );
}
