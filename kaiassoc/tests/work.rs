//! Memory follows the caps, not the input: a counting allocator totals what
//! the running thread asks for.

use kaiassoc::*;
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

/// A package of a million claims is refused on its count, before a byte is
/// made; one at the hard limit costs the cap's worth.
#[test]
fn a_package_of_a_million_claims_costs_nothing_and_one_at_the_limit_its_cap() {
    let owned: Vec<String> = (0..1_000_000).map(|i| format!("e{i}")).collect();
    let claims: Vec<&str> = owned.iter().map(String::as_str).collect();
    let types: Vec<String> = (0..1_000_000).map(|i| format!("x/e{i}")).collect();
    let types: Vec<&str> = types.iter().map(String::as_str).collect();
    let mut r = Registry::new();
    let before = asked();
    assert_eq!(r.add("many", &claims, &types), Err(Error::TooMany));
    assert_eq!(asked() - before, 0);
    let before = asked();
    let added = r
        .add("many", &claims[..MAX_OFFERED], &types[..MAX_OFFERED])
        .unwrap();
    assert_eq!(added.kept, 2 * MAX_CLAIMS);
    assert!(asked() - before < 64 * 1024, "{}", asked() - before);
}

/// A refused name allocates nothing, and a resolve costs the list it returns.
#[test]
fn resolving_costs_the_answer_and_a_refusal_nothing() {
    let mut r = Registry::new();
    for i in 0..MAX_PACKAGES {
        r.add(&format!("app{i}"), &["bin"], &["x/y"]).unwrap();
    }
    let long = "a".repeat(1 << 20);
    let before = asked();
    for _ in 0..100 {
        assert!(r.resolve(&long, Facts::default()).is_err());
        assert!(r.resolve("a\0b", Facts::default()).is_err());
    }
    assert_eq!(asked() - before, 0);
    let before = asked();
    for _ in 0..1000 {
        let res = r
            .resolve(
                "f.bin",
                Facts {
                    sniffed: Some("x/y"),
                    ext: ExtVerdict::Unknown,
                },
            )
            .unwrap();
        assert_eq!(res.apps.len(), MAX_LIST);
    }
    let per = (asked() - before) / 1000;
    assert!(per < 8 * 1024, "{per}");
}
