//! Work and memory bounds, counted (not timed) with a per-thread allocator:
//! reading a reply allocates nothing, and selection allocates a fixed number
//! of times however many samples a hostile server floods in.

mod common;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use common::*;
use kaintp::{Query, Time, decide, select};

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
fn a_query_and_its_reply_allocate_nothing() {
    let (_, good, got) = exchange(1, Time::unix(T0), 20, 40, |_| {});
    let r = rules();
    let (_, calls, bytes) = count(|| {
        for i in 0..20_000u32 {
            let mut q = Query::new(1, nonce(1), Time::unix(T0)).unwrap();
            let _ = q.packet();
            let mut b = good.clone();
            let _ = (b.len(), i);
            b.truncate(48);
            let _ = q.reply(&b, got, &r);
            // A damaged copy is refused just as cheaply.
            let _ = q.reply(&b[..47], got, &r);
        }
    });
    // Only the clone of the bytes above (one per round), none by the crate.
    assert_eq!(calls, 20_000, "{bytes}");
}

#[test]
fn replies_cost_the_same_good_or_bad() {
    let r = rules();
    for edit in [0u8, 1, 2, 3] {
        let (_, good, got) = exchange(1, Time::unix(T0), 20, 40, |s| match edit {
            1 => s.stratum = 0,
            2 => s.origin ^= 1,
            3 => s.li = 3,
            _ => {}
        });
        let mut q = Query::new(1, nonce(1), Time::unix(T0)).unwrap();
        let (_, calls, _) = count(|| {
            for _ in 0..1000 {
                let _ = q.reply(&good, got, &r);
            }
        });
        assert_eq!(calls, 0, "edit {edit}");
    }
}

#[test]
fn selection_allocates_a_fixed_number_of_times() {
    let r = rules();
    let mut per = Vec::new();
    for n in [1u32, 3, 10, 40, 64] {
        let s: Vec<_> = (0..n).map(|i| sample(i, i64::from(i % 5))).collect();
        let (v, calls, _) = count(|| select(&s, &r));
        assert!(v.is_ok());
        per.push(calls);
    }
    // The same handful of vectors whatever the number of servers.
    assert!(per.iter().all(|&c| c <= 5), "{per:?}");
}

#[test]
fn a_flood_of_samples_from_a_few_servers_stays_in_a_small_table() {
    let r = rules();
    let one = sample(1, 10);
    let two = sample(2, 12);
    let three = sample(3, 3_600_000);
    let mut flood = Vec::new();
    for i in 0..100_000 {
        flood.push([one, two, three][i % 3]);
    }
    let (v, calls, bytes) = count(|| select(&flood, &r));
    assert_eq!(v.unwrap().total, 3);
    assert!(calls <= 5, "{calls}");
    // The copy and the sort's scratch are linear in the input, no more than
    // three times its size; the vectors after them hold at most three entries.
    assert!(
        bytes <= 3 * flood.len() * std::mem::size_of_val(&flood[0]),
        "{bytes}"
    );
}

#[test]
fn decide_allocates_nothing() {
    let r = rules();
    let v = select(&[sample(1, 3)], &r).unwrap();
    let (_, calls, _) = count(|| {
        for _ in 0..10_000 {
            let _ = decide(&v, 1, Time::unix(T0), &r);
        }
    });
    assert_eq!(calls, 0);
}
