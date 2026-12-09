//! Memory follows the candidates kept, not the text: URLs are borrowed, the
//! descriptor tokenizer holds nothing, and the choice allocates nothing.

use kaisrcset::{Env, Sizes, parse_srcset, select};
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
fn refusals_and_empty_and_dropped_ask_for_nothing() {
    let huge = "a".repeat(2 << 20);
    let bad = "a 0w,".repeat(40_000);
    let empty = " , ".repeat(1000);
    let big_url = format!("{} 1x", "u".repeat(200_000));
    for (s, n) in [(&huge, 0), (&bad, 0), (&empty, 0)] {
        assert_eq!(asked(|| drop(parse_srcset(s))), n, "{:.12}", s);
    }
    // One candidate with a 200 KB URL: the URL is borrowed, not copied.
    assert!(asked(|| drop(parse_srcset(&big_url))) < 1024);
}

#[test]
fn a_srcset_asks_for_its_candidates_only_and_the_choice_for_nothing() {
    let s = "u.png 1x, ".repeat(1000);
    let n = asked(|| drop(parse_srcset(&s)));
    // 1000 candidates of 40 bytes, grown by doubling: well under 100 KiB.
    assert!(n < 100 * 1024, "{n}");
    let list = parse_srcset(&s).unwrap();
    assert_eq!(
        asked(|| {
            let _ = select(&list, 300.0, 2.0);
        }),
        0
    );
}

#[test]
fn sizes_cost_follows_the_entries() {
    let env = Env {
        viewport_w: 900.0,
        em: 16.0,
    };
    let text = "(min-width: 100px) and (max-width: 5000px) 10vw, ".repeat(60);
    let n = asked(|| {
        let s = Sizes::parse(&text).unwrap();
        assert!(s.slot_width(&env) > 0.0);
    });
    assert!(n < 64 * 1024, "{n}");
    // Evaluating again costs only the evaluator's small lists.
    let s = Sizes::parse(&text).unwrap();
    assert!(
        asked(|| {
            let _ = s.slot_width(&env);
        }) < 4096
    );
}
