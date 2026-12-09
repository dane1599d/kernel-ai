//! The work a read does stays in proportion to the file: allocations are
//! counted per thread (`thread_local`), so tests running at once do not
//! count each other's.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use kaimbox::{Format, Limits, Reader};

struct Counting;

thread_local! {
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
    /// Bytes held now, and the most held since the last reset.
    static LIVE: Cell<usize> = const { Cell::new(0) };
    static PEAK: Cell<usize> = const { Cell::new(0) };
}

fn grow(by: usize) {
    let _ = LIVE.try_with(|live| {
        live.set(live.get() + by);
        let _ = PEAK.try_with(|peak| peak.set(peak.get().max(live.get())));
    });
}

fn shrink(by: usize) {
    let _ = LIVE.try_with(|live| live.set(live.get().saturating_sub(by)));
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCS.try_with(|n| n.set(n.get() + 1));
        grow(layout.size());
        // SAFETY: the caller's layout is passed on unchanged.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        shrink(layout.size());
        // SAFETY: `ptr` came from `System.alloc` with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let _ = ALLOCS.try_with(|n| n.set(n.get() + 1));
        shrink(layout.size());
        grow(new_size);
        // SAFETY: as for `alloc` and `dealloc`.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// Allocations made while `f` runs on this thread, and the most bytes held
/// at once beyond those held before.
fn counted(f: impl FnOnce()) -> (usize, usize) {
    let before = LIVE.with(Cell::get);
    PEAK.with(|peak| peak.set(before));
    let allocs = ALLOCS.with(Cell::get);
    f();
    (
        ALLOCS.with(Cell::get) - allocs,
        PEAK.with(Cell::get) - before,
    )
}

const ENV: &str = "From a@b.example Fri Jul  8 12:08:34 2011";

/// About 4 MiB of each shape, read in 64 KiB chunks with each message taken
/// as it comes: allocations stay a few per message, and the memory held at
/// once stays under five times the message cap, not the file's size, even
/// when a lying `Content-Length` holds pieces back.
#[test]
fn reading_costs_in_proportion_to_messages_not_the_file() {
    let shapes = [
        (
            "small messages",
            format!("{ENV}\nSubject: s\n\nhi\n\n").repeat(70_000),
        ),
        (
            "long bodies",
            format!("{ENV}\nSubject: l\n\n{}\n\n", "line of text\n".repeat(5000)).repeat(64),
        ),
        (
            "quoted lines",
            format!("{ENV}\n\n{}\n", ">From x\n>>From y\n".repeat(10_000)).repeat(25),
        ),
        ("held by length", {
            let body = format!("a\n\n{ENV}\nb\n");
            format!("{ENV}\nContent-Length: {}\n\n{body}\n", body.len()).repeat(60_000)
        }),
        (
            "lying length",
            format!("{ENV}\nContent-Length: 99999999\n\nx\n\n").repeat(60_000),
        ),
        (
            "long lines",
            format!("{ENV}\n\n{}\n\n", "y".repeat((1 << 20) - 10)).repeat(4),
        ),
    ];
    // A 2 MiB message cap, so what the cap bounds shows.
    let limits = Limits {
        max_message: 2 << 20,
        ..Limits::default()
    };
    for (shape, file) in shapes {
        let mut messages = 0;
        let (allocs, peak) = counted(|| {
            let mut reader = Reader::new(Format::Mboxcl, limits.clone());
            for chunk in file.as_bytes().chunks(64 << 10) {
                reader.push(chunk).unwrap();
                while reader.take_message().is_some() {
                    messages += 1;
                }
            }
            reader.finish().unwrap();
            while reader.take_message().is_some() {
                messages += 1;
            }
        });
        eprintln!(
            "{shape}: {messages} messages, {allocs} allocations, {peak} bytes held at most, {} read",
            file.len()
        );
        // A growing message doubles its buffer, so long ones cost a few more,
        // and the pieces a length joins are copied into the hold and out.
        assert!(allocs <= 16 * messages + file.len() / 4096, "{shape}");
        // The hold's bound (split/hold.rs): its buffer about twice the cap,
        // and its records at most about 2.5 times it.
        assert!(peak < 5 * limits.max_message, "{shape}");
    }
}
