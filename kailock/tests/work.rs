//! Memory stays where it was: a counting allocator totals what the running
//! thread asks for.

use kailock::*;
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

fn asked() -> usize {
    ASKED.with(Cell::get)
}

struct No;
impl Verifier for No {
    fn verify(&mut self, _: &[u8]) -> bool {
        false
    }
}

/// A megabyte passphrase is turned away on its length: nothing is made for it.
#[test]
fn a_huge_secret_costs_nothing() {
    let mut l = Lock::new(
        Config {
            kind: Kind::Passphrase,
            idle_ms: 60_000,
        },
        Start::FirstSetup,
        0,
    );
    l.lock(Why::WinL, 0);
    l.take_effects();
    let huge = "x".repeat(1 << 20);
    let before = asked();
    for _ in 0..1000 {
        assert_eq!(
            l.attempt(&huge, 0, &mut Mem::default(), &mut No),
            Err(Refused::Malformed)
        );
    }
    assert_eq!(asked() - before, 0);
}

/// A flood of tries holds a handful of bytes each: the saved form is 13 bytes
/// and the effects are taken as they come.
#[test]
fn a_flood_of_tries_costs_a_few_bytes_each() {
    let mut l = Lock::new(
        Config {
            kind: Kind::Pin,
            idle_ms: 60_000,
        },
        Start::FirstSetup,
        0,
    );
    l.lock(Why::WinL, 0);
    l.take_effects();
    let mut now = 0;
    let before = asked();
    for _ in 0..100_000 {
        now += MAX_WAIT_MS;
        let _ = l.attempt("0000", now, &mut Mem::default(), &mut No);
        drop(l.take_effects());
    }
    let per_try = (asked() - before) / 100_000;
    assert!(per_try < 256, "{per_try}");
    // Refused tries (inside the wait) cost nothing.
    let before = asked();
    for _ in 0..100_000 {
        let _ = l.attempt("0000", now, &mut Mem::default(), &mut No);
    }
    assert_eq!(asked() - before, 0);
}

#[derive(Default)]
struct Mem {
    bytes: Vec<u8>,
    fail: bool,
}

impl Store for Mem {
    fn save(&mut self, bytes: &[u8]) -> bool {
        if self.fail {
            return false;
        }
        self.bytes = bytes.to_vec();
        true
    }
}
