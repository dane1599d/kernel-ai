//! The editor's work and memory bounds, whatever the table: a counting global
//! allocator, per thread (the test harness allocates on its own threads), so
//! these tests may run in parallel.

mod common;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use common::*;
use diskmap::{EditError, Editor, Place, read};

struct Counting;

thread_local! {
    static CALLS: Cell<usize> = const { Cell::new(0) };
    static BYTES: Cell<usize> = const { Cell::new(0) };
}

fn add(n: usize) {
    let _ = CALLS.try_with(|c| c.set(c.get() + 1));
    let _ = BYTES.try_with(|b| b.set(b.get() + n));
}

// SAFETY: every call goes straight to the system allocator; the counters are
// thread-local cells that never allocate.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        add(l.size());
        // SAFETY: the caller's layout is passed on unchanged.
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        // SAFETY: `p` came from this allocator with this layout.
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        add(n);
        // SAFETY: as for `dealloc`, and `n` is the caller's new size.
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

/// An editor of `n` 1 MiB partitions, read from a disk diskmap wrote.
fn with(sector: usize, n: u32) -> (Sparse, Editor) {
    let m = mib(sector);
    let disk = made(sector, 160 * m, &[]);
    let mut ed = editor(&disk);
    for i in 0..n {
        let name = units(&format!("partition {i}"));
        ed.add(part(g(i + 1), &name, Place::Largest, Some(m)))
            .unwrap();
    }
    let disk = written(&disk, &ed);
    (disk.clone(), editor(&disk))
}

#[test]
fn each_edit_allocates_a_bounded_amount_whatever_the_table() {
    for sector in [512, 4096] {
        for n in [0, 1, 64, 127, 128] {
            let (disk, mut ed) = with(sector, n);
            let table = read(&mut disk.clone()).unwrap();
            // Taking a table checks it with the writer: about two arrays.
            let lba0 = mbr(&disk);
            let (made, calls, bytes) = count(|| Editor::new(table, &lba0, sector, disk.sectors));
            assert!(made.is_ok());
            assert!(calls <= 16 && bytes <= 64 * 1024, "new: {calls} {bytes}");
            // The free extents: the partitions' ranges sorted, and the list.
            let (_, calls, bytes) = count(|| ed.free());
            assert!(calls <= 2 && bytes <= 2 * 129 * 16, "free: {calls} {bytes}");
            // An add: the free list, the name, and room for one more entry.
            let name = units("a name of thirty-six UTF-16 units...");
            assert_eq!(name.len(), 36);
            let (r, calls, bytes) = count(|| {
                ed.add(part(g(900), &name, Place::Largest, None))
                    .map(|_| ())
            });
            let want = if n == 128 {
                Err(EditError::Full)
            } else {
                Ok(())
            };
            assert_eq!(r, want);
            assert!(calls <= 12 && bytes <= 24 * 1024, "add: {calls} {bytes}");
            // Grows and deletes allocate nothing.
            let (_, calls, _) = count(|| ed.grow(g(900), None).map(|_| ()));
            assert_eq!(calls, 0, "grow");
            let (_, calls, _) = count(|| ed.delete(g(900)).map(|_| ()));
            assert_eq!(calls, 0, "delete");
            // A write: the writer's two arrays and three sectors.
            let (w, calls, bytes) = count(|| ed.write());
            assert!(w.is_ok());
            assert!(calls <= 16 && bytes <= 64 * 1024, "write: {calls} {bytes}");
        }
    }
}

/// A full table, a name too long (a million units), a unique GUID that is
/// not one and a shrink are refused before anything is allocated. Not every
/// refusal is: a lone surrogate or NUL (`BadName`) is found while the name is
/// decoded into its `String`, and a place, a length or no room (`NoSpace`,
/// `Overlap`, `OutsideUsable`) after that.
#[test]
fn refusals_allocate_nothing() {
    let (_, mut ed) = with(512, 128);
    let huge = vec![0x61u16; 1 << 20];
    let (r, calls, _) = count(|| {
        ed.add(part(g(900), &huge, Place::Largest, None))
            .map(|_| ())
    });
    assert_eq!((r, calls), (Err(EditError::Full), 0));
    assert!(ed.delete(g(1)).is_ok());
    let (r, calls, _) = count(|| {
        ed.add(part(g(900), &huge, Place::Largest, None))
            .map(|_| ())
    });
    assert_eq!((r, calls), (Err(EditError::NameTooLong), 0));
    let (r, calls, _) = count(|| {
        ed.add(part(g(2), &huge[..1], Place::Largest, None))
            .map(|_| ())
    });
    assert_eq!((r, calls), (Err(EditError::NotUnique), 0));
    let (r, calls, _) = count(|| ed.grow(g(2), Some(1)).map(|_| ()));
    assert_eq!((r, calls), (Err(EditError::Shrink), 0));
}
