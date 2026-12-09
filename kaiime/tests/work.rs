//! The method asks the allocator for nothing, however much is typed.

use kaiime::Ime;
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
fn typing_backspacing_and_committing_allocate_nothing() {
    let keys: Vec<char> = "rkqtgksrmfdlfrk Rk".chars().collect();
    CALLS.with(|c| c.set(0));
    let mut ime = Ime::new();
    let mut bytes = 0;
    for i in 0..1_000_000usize {
        let s = match i % 7 {
            0 => ime.backspace(),
            5 => ime.commit(),
            _ => ime.key(keys[i % keys.len()], i % 11 == 0),
        };
        bytes += s.commit.as_str().len() + s.preedit.as_str().len();
    }
    assert!(bytes > 0);
    assert_eq!(CALLS.with(Cell::get), 0);
}
