//! The block cache keeps its blocks out of the heap `fs` works in: they come in
//! 4 MiB pieces, which its allocator maps apart (`kabi::heap::BIG_BYTES`), so a
//! full cache leaves no holes there. A test binary of its own, with one test:
//! the allocator below counts every allocation in it.

use kaifs::cache::Cached;
use kaifs::{BLOCK, BlockDev, MemDisk};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

const MAPPED_APART: usize = 4 << 20;

/// Counts the bytes live in allocations under [`MAPPED_APART`].
struct Counting;
static HEAP: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call goes to `System` as it came.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.size() < MAPPED_APART {
            HEAP.fetch_add(layout.size(), Relaxed);
        }
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if layout.size() < MAPPED_APART {
            HEAP.fetch_sub(layout.size(), Relaxed);
        }
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

#[test]
fn a_full_caches_blocks_are_not_in_the_heap() {
    let blocks = (16 << 20) / BLOCK;
    let mut cached = Cached::new(MemDisk::new(blocks as u64), blocks);
    let before = HEAP.load(Relaxed);
    // Reads, as an empty `MemDisk` allocates nothing for one.
    for addr in 0..blocks as u64 {
        cached.read(addr, &mut [0; BLOCK]).unwrap();
    }
    assert_eq!(cached.len(), blocks);
    let kept = HEAP.load(Relaxed) - before;
    assert!(kept < 1 << 20, "{kept} bytes in the heap");
}
