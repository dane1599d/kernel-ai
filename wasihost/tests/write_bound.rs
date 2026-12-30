//! H8-20: `fd_write` takes the size of a call from its iovec table and refuses
//! or caps it before copying anything, so a guest asking for gigabytes costs
//! the host no more than the table.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use wasihost::{Limits, Tree, Wasi};

/// The largest single allocation since the last reset.
static LARGEST: AtomicUsize = AtomicUsize::new(0);

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LARGEST.fetch_max(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new: usize) -> *mut u8 {
        LARGEST.fetch_max(new, Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, new) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

const MEMORY: usize = 1 << 16;
const OUT: u64 = (MEMORY - 4) as u64;

/// 1024 iovecs, each all of memory.
fn memory() -> Vec<u8> {
    let mut mem = vec![0u8; MEMORY];
    for i in 0..1024 {
        mem[i * 8 + 4..i * 8 + 8].copy_from_slice(&(MEMORY as u32).to_le_bytes());
    }
    mem
}

#[test]
fn a_write_of_64_mib_from_64_kib_of_memory_copies_nothing() {
    let limits = Limits {
        fds: 8,
        output_bytes: 16,
    };
    let mut w = Wasi::new(Tree::default(), &["wcc"], limits).unwrap();
    let mut mem = memory();
    LARGEST.store(0, Ordering::Relaxed);
    assert_eq!(w.call("fd_write", &mut mem, &[1, 0, 1024, OUT]), Ok(0));
    assert!(LARGEST.load(Ordering::Relaxed) < 1 << 20);
    // The whole call is reported written, and the sink kept its room.
    assert_eq!(
        u32::from_le_bytes(mem[MEMORY - 4..].try_into().unwrap()),
        64 << 20
    );
    assert_eq!(w.stdout().len(), 16);
}

#[test]
fn a_write_to_a_file_past_the_scratch_room_is_refused_before_it_is_copied() {
    let mut w = Wasi::new(Tree::default(), &["wcc"], Limits::default()).unwrap();
    let mut mem = memory();
    // Create /w/f (the preopen is fd 4) for writing, at fd 6; the path sits
    // where the iovecs' ranges overlap it, which the copy never touches.
    mem[0x4000] = b'f';
    let (rights, creat) = (1 << 6 | 1 << 1, 1);
    let args = [4, 0, 0x4000, 1, creat, rights, rights, 0, OUT];
    assert_eq!(w.call("path_open", &mut mem, &args), Ok(0));
    let fd = u64::from(u32::from_le_bytes(mem[MEMORY - 4..].try_into().unwrap()));
    LARGEST.store(0, Ordering::Relaxed);
    // 64 MiB is past the tree's 32 MiB of scratch.
    let refused = w.call("fd_write", &mut mem, &[fd, 0, 1024, OUT]).unwrap();
    assert_ne!(refused, 0);
    assert!(LARGEST.load(Ordering::Relaxed) < 1 << 20);
    assert_eq!(w.tree().read("/w/f"), Some(&b""[..]));
    assert_eq!(w.tree().scratch_used(), 0);
}
