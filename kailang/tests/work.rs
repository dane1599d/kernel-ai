//! Work: what hostile input costs. Allocations are counted per thread (a
//! thread-local counter in the global allocator), so tests running side by side
//! do not count each other's.

use kailang::{AcceptLanguage, LanguageTag, MAX_HEADER_LEN, MAX_RANGES, Range};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;

thread_local! {
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
    static BYTES: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
        let _ = BYTES.try_with(|c| c.set(c.get() + l.size()));
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// (allocations, bytes) `f` made on this thread.
fn cost<R>(f: impl FnOnce() -> R) -> (R, usize, usize) {
    let (a0, b0) = (ALLOCS.get(), BYTES.get());
    let r = f();
    (r, ALLOCS.get() - a0, BYTES.get() - b0)
}

#[test]
fn input_refused_by_its_bytes_costs_no_allocation() {
    let long = "a".repeat(1_000_000);
    let nonascii = "en-é".repeat(10);
    let stray = "en US";
    for s in [long.as_str(), nonascii.as_str(), stray, ""] {
        let (r, allocs, _) = cost(|| LanguageTag::parse(s));
        assert!(r.is_err());
        assert_eq!(allocs, 0, "{:?}", &s[..s.len().min(12)]);
        let (r, allocs, _) = cost(|| Range::parse(s));
        assert!(r.is_err());
        assert_eq!(allocs, 0);
    }
}

#[test]
fn a_header_over_the_byte_cap_costs_no_allocation() {
    let huge = "en,".repeat(500_000);
    let (r, allocs, _) = cost(|| AcceptLanguage::parse(&huge));
    assert!(r.is_err());
    assert_eq!(allocs, 0);
    let accents = "é".repeat(100);
    let (r, allocs, _) = cost(|| AcceptLanguage::parse(&accents));
    assert!(r.is_err());
    assert_eq!(allocs, 0);
}

#[test]
fn a_tag_with_too_many_subtags_is_counted_before_it_is_split() {
    let many = format!("en-{}", "a-".repeat(30));
    let (r, allocs, _) = cost(|| LanguageTag::parse(&many[..many.len() - 1]));
    assert!(r.is_err());
    assert_eq!(allocs, 0);
}

#[test]
fn the_worst_accepted_tag_and_header_are_bounded() {
    // Every subtag as long as it may be, up to the cap on bytes.
    let t = "en-x-abcdefgh-abcdefgh-abcdefgh-abcdefgh-abcdefgh-abcdefgh";
    let (r, allocs, bytes) = cost(|| LanguageTag::parse(t));
    assert!(r.is_ok());
    assert!(allocs <= 40, "{allocs} allocations");
    assert!(bytes <= 2048, "{bytes} bytes");
    // A header at the cap on ranges.
    let h = (0..MAX_RANGES)
        .map(|i| format!("a{}", (b'a' + (i % 26) as u8) as char))
        .collect::<Vec<_>>()
        .join(", ");
    let (r, allocs, bytes) = cost(|| AcceptLanguage::parse(&h));
    assert!(r.is_ok());
    assert!(allocs <= 400, "{allocs} allocations");
    assert!(bytes <= 16 * 1024, "{bytes} bytes");
    // One range past it: refused as soon as it is seen, not after reading the rest.
    let over = format!("{h}, en, en, en, en");
    assert!(over.len() < MAX_HEADER_LEN);
    let (r, allocs2, _) = cost(|| AcceptLanguage::parse(&over));
    assert!(r.is_err());
    // The same 32 ranges are read and the 33rd refused unread: no more work than
    // the list at the cap.
    assert!(allocs2 <= allocs, "{allocs2} against {allocs}");
}

#[test]
fn a_header_of_empty_elements_costs_nothing_past_the_split() {
    let h = ",".repeat(MAX_HEADER_LEN);
    let (r, allocs, _) = cost(|| AcceptLanguage::parse(&h));
    assert!(r.unwrap().preferences().is_empty());
    assert_eq!(allocs, 0);
}
