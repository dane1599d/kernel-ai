//! Memory follows the caps: a hundred thousand pushes hold what fifty do, and
//! a refusal asks for nothing.

use kaisession::{MAX_ENTRIES, Session};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;
thread_local! {
    static LIVE: Cell<usize> = const { Cell::new(0) };
    static PEAK: Cell<usize> = const { Cell::new(0) };
    static ASKED: Cell<usize> = const { Cell::new(0) };
}

fn grow(n: usize) {
    LIVE.with(|l| l.set(l.get() + n));
    PEAK.with(|p| p.set(p.get().max(LIVE.with(Cell::get))));
    ASKED.with(|a| a.set(a.get() + n));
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

const A_: &str = "https://a.test:443";

#[test]
fn a_hundred_thousand_pushes_hold_what_fifty_hold() {
    let mut s = Session::new();
    s.navigate("https://a.test/", A_, "t").unwrap();
    let state = [7u8; 256];
    // Warm up to the cap, then count what a long run keeps.
    for _ in 0..MAX_ENTRIES * 2 {
        s.push_state("https://a.test/x", A_, &state).unwrap();
    }
    let live0 = LIVE.with(Cell::get);
    PEAK.with(|p| p.set(live0));
    for _ in 0..100_000 {
        s.push_state("https://a.test/x", A_, &state).unwrap();
    }
    let peak = PEAK.with(Cell::get) - live0;
    assert_eq!(s.len(), MAX_ENTRIES);
    // Fifty entries of a URL, an origin and 256 bytes is under 30 KB; the peak
    // over the start is a few entries' worth, not a function of the count.
    assert!(peak < 16 * 1024, "{peak}");
    assert!(LIVE.with(Cell::get) < live0 + 16 * 1024);
}

#[test]
fn refusals_and_moves_ask_for_nothing() {
    let mut s = Session::new();
    s.navigate("https://a.test/", A_, "t").unwrap();
    s.navigate("https://a.test/2", A_, "t").unwrap();
    let big = vec![0u8; 2 << 20];
    ASKED.with(|a| a.set(0));
    assert!(
        s.push_state("https://a.test/", "https://b.test:443", b"")
            .is_err()
    );
    assert!(s.push_state("https://a.test/", A_, &big).is_err());
    assert!(s.replace_state("", A_, b"").is_err());
    assert!(
        Session::new()
            .push_state("https://a.test/", A_, b"")
            .is_err()
    );
    for d in [-1, 1, i32::MIN, i32::MAX, 0] {
        let _ = s.go(d);
    }
    assert_eq!(ASKED.with(Cell::get), 0);
    // A blob with a count the bytes cannot hold asks for nothing either.
    let mut b = s.encode();
    b[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    let blob = b;
    ASKED.with(|a| a.set(0));
    assert!(Session::decode(&blob).is_err());
    assert_eq!(ASKED.with(Cell::get), 0);
}
