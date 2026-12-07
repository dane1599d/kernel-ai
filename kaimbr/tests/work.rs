//! Work and memory bounds: a table of any shape reads at most 1 + 128
//! sectors, and what it allocates is bounded by the entries it keeps. A
//! counting global allocator, per thread (the test harness allocates on its
//! own threads), so these tests may run in parallel.

mod common;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use common::*;
use kaimbr::{MAX_LOGICALS, Why};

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

/// The allocations and bytes this thread made while `f` ran.
fn count<R>(f: impl FnOnce() -> R) -> (R, usize, usize) {
    let (c, b) = (CALLS.get(), BYTES.get());
    let r = f();
    (r, CALLS.get() - c, BYTES.get() - b)
}

/// An extended partition of a million sectors with `n` EBRs, each a logical
/// partition and a link to the next.
fn chain(ss: usize, n: u32) -> Disk {
    let mut d = Disk::new(ss, 100_000_000);
    d.mbr(0, [E(0, 0x0F, 10_000, 1_000_000), NONE, NONE, NONE]);
    for i in 0..n {
        let at = 10_000 + 100 * u64::from(i);
        let link = if i + 1 < n {
            E(0, 0x0F, 100 * (i + 1), 1)
        } else {
            NONE
        };
        d.ebr(at, E(0, 0x83, 2, 50), link);
    }
    d
}

#[test]
fn a_chain_of_any_length_reads_at_most_129_sectors() {
    for ss in [512, 4096] {
        for n in [1, 10, 127, 128, 129, 1000, 10_000] {
            let d = chain(ss, n);
            let (out, calls, bytes) = count(|| d.outcome());
            let t = match out.unwrap() {
                kaimbr::Outcome::Mbr(t) => t,
                o => panic!("{o:?}"),
            };
            let want = (n as usize).min(MAX_LOGICALS);
            assert_eq!(t.partitions.len(), want, "n={n}");
            assert_eq!(d.reads.get(), 1 + want, "n={n}");
            assert_eq!(t.problems.len(), usize::from(n as usize > MAX_LOGICALS));
            if n as usize > MAX_LOGICALS {
                assert_eq!(t.problems[0].why, Why::EbrTooLong);
            }
            // The sector buffer, the vectors that hold the entries (grown by
            // doubling) and the result: well under what 129 sectors would be
            // if each were copied.
            assert!(calls < 80, "{calls} allocations");
            assert!(
                bytes < ss + 64 * 1024,
                "{bytes} bytes for {want} partitions"
            );
        }
    }
}

#[test]
fn loops_and_backward_links_cost_a_read_or_two() {
    let mut d = Disk::new(512, 1_000_000);
    d.mbr(0, [E(0, 0x0F, 10_000, 100_000), NONE, NONE, NONE]);
    d.ebr(10_000, E(0, 0x83, 2, 10), E(0, 0x0F, 0, 1));
    let (t, _, bytes) = count(|| d.table());
    assert_eq!((d.reads.get(), t.problems.len()), (2, 1));
    assert!(bytes < 4096);
    // Ten thousand disks that each loop differently.
    let mut rng = Rng(5);
    let mut most = 0;
    for _ in 0..10_000 {
        let mut d = Disk::new(512, 1_000_000);
        d.mbr(0, [E(0, 0x0F, 10_000, 100_000), NONE, NONE, NONE]);
        let (a, b) = ((rng.next() % 50) as u32, (rng.next() % 50) as u32);
        for i in 0..50u32 {
            let link = E(0, 0x0F, if i == 49 { a } else { (i + 1 + b) % 50 }, 1);
            d.ebr(10_000 + u64::from(i), E(0, 0x83, 2, 10), link);
        }
        let _ = d.table();
        most = most.max(d.reads.get());
    }
    assert!(most <= 51, "{most} reads on a 50-EBR ring");
}
