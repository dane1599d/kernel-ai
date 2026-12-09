//! Work bounds, counted with a per-thread allocator (the harness allocates on
//! other threads): input past the cap costs nothing, and input at the cap
//! costs memory in proportion to its length whatever it holds.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use weburl::{Error, Limits, Url};

struct Counting;

thread_local! {
    static CALLS: Cell<usize> = const { Cell::new(0) };
    static BYTES: Cell<usize> = const { Cell::new(0) };
}

fn add(n: usize) {
    let _ = CALLS.try_with(|c| c.set(c.get() + 1));
    let _ = BYTES.try_with(|b| b.set(b.get() + n));
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        add(l.size());
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        add(n);
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

fn count<R>(f: impl FnOnce() -> R) -> (R, usize, usize) {
    let (c, b) = (CALLS.get(), BYTES.get());
    let r = f();
    (r, CALLS.get() - c, BYTES.get() - b)
}

#[test]
fn input_past_the_cap_is_refused_without_an_allocation() {
    let huge = "a".repeat(Limits::default().max_len + 1);
    let (r, calls, bytes) = count(|| Url::parse(&huge));
    assert_eq!(r, Err(Error::TooLong));
    assert_eq!((calls, bytes), (0, 0));
    let mut url = Url::parse("http://x/").unwrap();
    let (r, calls, _) = count(|| url.set_hash(&huge));
    assert_eq!((r, calls), (Err(Error::TooLong), 0));
}

#[test]
fn input_at_the_cap_costs_in_proportion_to_its_length() {
    let max = Limits::default().max_len;
    let fill = |head: &str, unit: &str| {
        let mut s = String::from(head);
        while s.len() + unit.len() <= max {
            s.push_str(unit);
        }
        s
    };
    let cases = [
        fill("http://x/", "../"),
        fill("http://x/", "a/"),
        fill("http://x/", "/"),
        fill("http://x/", "\u{e9}"),
        fill("http://x/?", "\u{0}a"),
        fill("http://x/#", "\"<"),
        fill("http://", "@:"),
        fill("http://", "a."),
        fill("http://[", "1:"),
        fill("http://x:", "0"),
        fill("file:///", "C|/"),
        fill("sc:", "\u{10000}"),
        fill("sc://", "\u{e9}"),
        fill("a:", "\ta"),
    ];
    for input in &cases {
        let head: String = input.chars().take(12).collect();
        let (_, calls, bytes) = count(|| Url::parse(input));
        // The code points (4 bytes each), a component percent-encoded (3
        // bytes per input byte at most) in a buffer and then in the URL, each
        // grown by doubling: 19 at worst today. Calls grow with the log of the
        // length (44 at most today), never with the count of segments or `@`s.
        assert!(bytes <= 24 * input.len(), "{bytes} bytes for {head:?}…");
        assert!(calls <= 64, "{calls} allocations for {head:?}…");
    }
}

#[test]
fn a_file_path_that_stays_empty_costs_no_allocation_per_segment() {
    let max = Limits::default().max_len;
    let mut input = String::from("file:///");
    while input.len() + 5 <= max {
        input.push_str("a/../");
    }
    let (r, calls, bytes) = count(|| Url::parse(&input));
    assert_eq!(r.map(|u| u.href()), Ok(String::from("file:///")));
    assert!(calls <= 64, "{calls} allocations");
    assert!(bytes <= 24 * input.len(), "{bytes} bytes");
}
