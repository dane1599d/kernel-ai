//! What the world clocks ask the allocator for, per thread (so the test
//! harness's own threads add nothing).

use kaialarm::{MAX_CLOCKS, WorldClocks, WorldError};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use tzcore::Zone;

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
fn a_refused_clock_costs_nothing_and_a_full_list_is_bounded() {
    let zone = Zone::from_rule("UTC0").unwrap();
    let mut w = WorldClocks::new();
    let kb = "x".repeat(1 << 10);
    let mega = "x".repeat(1 << 20);
    for big in [&kb, &mega] {
        let z = zone.clone();
        let (r, asked) = counted(|| w.add("A", big, z));
        assert_eq!(r, Err(kaialarm::WorldError::TooLong));
        // The zone passed in is dropped, nothing is copied.
        assert_eq!(asked, 0, "{} bytes", big.len());
    }
    let (r, asked) = counted(|| w.add("A", "", zone.clone()));
    assert_eq!(r, Err(WorldError::BadText));
    assert!(asked <= 64, "{asked}");
    // A full list of the longest names: what it holds is bounded.
    let name = |i: usize| format!("{i:02}{}", "n".repeat(60));
    let label = "l".repeat(64);
    let (_, asked) = counted(|| {
        for i in 0..MAX_CLOCKS {
            w.add(&name(i), &label, zone.clone()).unwrap();
        }
    });
    // 32 clocks of two 64-byte strings, a zone and the list's own growth.
    assert!(asked < 32 * (2 * 64 + 400) + 4096, "{asked}");
    let (r, asked) = counted(|| w.add("another", "x", zone.clone()));
    assert_eq!(r, Err(WorldError::Full));
    assert!(asked <= 64, "{asked}");
    let (rows, asked) = counted(|| w.rows(&zone, 1_700_000_000).len());
    assert_eq!(rows, MAX_CLOCKS);
    // One Vec of rows and nothing else (a row is under 96 bytes).
    assert!(asked <= MAX_CLOCKS * 96, "{asked}");
}
