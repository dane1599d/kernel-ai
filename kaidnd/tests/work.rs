//! A drag costs what its offer costs: motion, hover and release allocate
//! nothing, however many.

use kaidnd::{Accepts, Dnd, Event, Offer, Win};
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

#[test]
fn a_million_motions_grow_nothing() {
    let mut d = Dnd::new();
    let all = Accepts {
        text: true,
        files: true,
    };
    for i in 0..8 {
        d.set_accepts(Win(i), all).unwrap();
    }
    d.press(Win(0), (0, 0), Offer::Text("hello".into()))
        .unwrap();
    ASKED.with(|a| a.set(0));
    let mut started = 0;
    for i in 0..1_000_000i32 {
        let ev = d.motion((i % 4000, i % 3000), Some(Win((i % 8) as u32)));
        started += usize::from(ev == Event::Started);
    }
    assert_eq!(started, 1);
    assert_eq!(ASKED.with(Cell::get), 0);
    // The drop and the read move the offer; they do not copy it.
    let ev = d.release(Some(Win(1)));
    assert!(matches!(ev, Event::Dropped { .. }));
    assert!(d.take(Win(1)).is_ok());
    assert_eq!(ASKED.with(Cell::get), 0);
}

#[test]
fn a_refused_offer_asks_for_nothing_and_a_big_text_is_not_copied() {
    let mut d = Dnd::new();
    let big = "a".repeat(1 << 20);
    // Built first: only what the machine asks for is counted.
    let too_long = Offer::Text(format!("{big}a"));
    let outside = Offer::Files(vec!["/etc/x".into(); 300]);
    ASKED.with(|a| a.set(0));
    assert!(d.press(Win(0), (0, 0), too_long).is_err());
    assert!(d.press(Win(0), (0, 0), outside).is_err());
    assert_eq!(ASKED.with(Cell::get), 0);
    let o = Offer::Text(big);
    ASKED.with(|a| a.set(0));
    d.press(Win(0), (0, 0), o).unwrap();
    assert_eq!(ASKED.with(Cell::get), 0);
}
