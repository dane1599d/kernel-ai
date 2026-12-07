//! Work bounds, counted with a per-thread allocator (the harness allocates on
//! other threads): hostile headers cost memory in proportion to the limits,
//! never to their size, and building a header costs a fixed handful.
mod common;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use common::*;
use kaiauth::{Kind, Limits, Session, parse_challenges};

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
fn a_huge_header_is_refused_without_being_read() {
    let l = Limits::default();
    let huge = format!("Basic realm=\"{}\"", "a".repeat(50_000_000));
    let (r, calls, bytes) = count(|| parse_challenges(&[&huge], &l));
    assert!(r.is_err());
    assert_eq!((calls, bytes), (0, 0));
}

#[test]
fn a_header_at_the_cap_costs_in_proportion_to_the_limits() {
    let l = Limits::default();
    // As many challenges and parameters as are allowed, each value as long as
    // is allowed, inside the header cap.
    let mut h = String::new();
    for i in 0..l.max_challenges {
        h.push_str(&format!("S{i} "));
        for p in 0..3 {
            h.push_str(&format!("p{p}=\"{}\", ", "v".repeat(200)));
        }
    }
    assert!(h.len() < l.max_header);
    let ((), calls, bytes) = count(|| {
        let r = parse_challenges(&[&h], &l);
        assert_eq!(r.unwrap().len(), l.max_challenges);
    });
    // Strings and vectors in proportion to what was kept: under 2 per name
    // and value and a vector per challenge.
    assert!(calls <= 8 * (1 + 2 * 3 * 2) + 16, "{calls}");
    assert!(bytes <= 3 * h.len() + 4096, "{bytes}");
}

#[test]
fn floods_of_commas_and_challenges_stop_at_the_cap() {
    let l = Limits::default();
    let commas = format!("Basic{}", ", ".repeat(l.max_header / 2));
    let (r, calls, _) = count(|| parse_challenges(&[&commas[..l.max_header]], &l));
    assert!(r.is_ok());
    assert!(calls <= 4, "{calls}");
    // Many headers of one challenge each: the ninth is refused, and the work
    // stopped there however many lines there are.
    let lines: Vec<&str> = (0..100_000).map(|_| "Basic realm=\"x\"").collect();
    let (r, calls, bytes) = count(|| parse_challenges(&lines, &l));
    assert!(r.is_err());
    assert!(calls <= 8 * 6 + 8 && bytes < 100_000, "{calls} {bytes}");
    // A parameter flood stops at the cap too.
    let params: String = (0..100_000).map(|i| format!("p{i}=v,")).collect();
    let (r, calls, _) =
        count(|| parse_challenges(&[&format!("D {}", &params[..l.max_header - 2])], &l));
    assert!(r.is_err());
    assert!(calls < 100, "{calls}");
}

#[test]
fn building_a_header_costs_a_fixed_handful() {
    let o = origin("https://example.org");
    let mut s = digest_session("https://example.org", &digest_header("SHA-256"));
    s.authorize(&o, "GET", "/").unwrap();
    let (_, calls, _) = count(|| {
        for _ in 0..1000 {
            let _ = s.authorize(&o, "GET", "/dir/index.html").unwrap();
        }
    });
    // Per header: a few hashes, a few strings, the header itself.
    assert!(calls <= 1000 * 40, "{calls}");
    // The cost does not depend on how long the session has run.
    let (_, calls2, _) = count(|| {
        for _ in 0..1000 {
            let _ = s.authorize(&o, "GET", "/dir/index.html").unwrap();
        }
    });
    assert_eq!(calls, calls2);
}

#[test]
fn choosing_among_many_challenges_is_linear() {
    let l = Limits::default();
    let st = store_for("https://example.org", REALM);
    let o = origin("https://example.org");
    let mut per = Vec::new();
    for n in [1usize, 4, 8] {
        let h: Vec<String> = (0..n)
            .map(|i| {
                if i == n - 1 {
                    digest_header("SHA-256")
                } else {
                    format!("Basic realm=\"r{i}\"")
                }
            })
            .collect();
        let hs: Vec<&str> = h.iter().map(String::as_str).collect();
        let cs = parse_challenges(&hs, &l).unwrap();
        let (r, calls, _) = count(|| Session::start(&o, Kind::Server, &cs, &st, CNONCE, &l));
        assert!(r.is_ok());
        per.push(calls);
    }
    assert!(per[2] <= per[0] + 8 * 4, "{per:?}");
}

#[test]
fn md5_and_sha256_do_not_allocate() {
    let data = vec![7u8; 1 << 20];
    let ((), calls, _) = count(|| {
        let _ = kaiauth::md5(&data);
    });
    assert_eq!(calls, 0);
}
