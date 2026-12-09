//! A copy holds the content once and a read holds nothing more: a counting
//! allocator totals what the running thread asks for.

use deskcore::clip::{Clip, Content, Kind};
use deskcore::desk::WindowId;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;
thread_local! {
    static ASKED: Cell<usize> = const { Cell::new(0) };
    static CALLS: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ASKED.with(|a| a.set(a.get() + l.size()));
        CALLS.with(|a| a.set(a.get() + 1));
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        ASKED.with(|a| a.set(a.get() + n));
        CALLS.with(|a| a.set(a.get() + 1));
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

fn asked() -> usize {
    ASKED.with(Cell::get)
}

/// Refused content costs nothing: an over-cap text, a hostile picture and a
/// bad path are turned away before a byte is made for them (the caller's own
/// buffer is the only one).
#[test]
fn a_refused_copy_allocates_nothing() {
    let w = WindowId(1);
    let mut clip = Clip::new();
    let big = Content::Text("x".repeat((1 << 20) + 1));
    let img = Content::Image {
        w: 1,
        h: 1 << 13,
        stride: 1 << 20,
        rgba: vec![0; 4],
    };
    let files = Content::Files(vec!["/home/user/../x".to_string()]);
    let nul = Content::Text("a\0".repeat(1000));
    let before = asked();
    for c in [big, img, files, nul] {
        assert!(clip.copy("app", c, false).is_err());
    }
    // The app name and the harness aside, nothing was made.
    assert!(asked() - before < 256, "{}", asked() - before);
    let _ = w;
}

/// A big text is copied once (its normalised form), and a read hands out a
/// borrow: no second copy.
#[test]
fn a_copy_makes_one_copy_and_a_read_none() {
    let n = 1 << 19;
    let src = "line\r\n".repeat(n / 6);
    let mut clip = Clip::new();
    let content = Content::Text(src.clone());
    let before = asked();
    clip.copy("app", content, false).unwrap();
    let copy_cost = asked() - before;
    // CR LF becomes LF: one new buffer, no more.
    assert!(copy_cost < src.len() + 1024, "{copy_cost}");
    // Text with no CR is kept as the caller gave it.
    let plain = Content::Text("line\n".repeat(n / 6));
    let before = asked();
    clip.copy("app", plain, false).unwrap();
    assert!(asked() - before < 256, "{}", asked() - before);
    clip.copy("app", Content::Text(src.clone()), false).unwrap();
    let w = WindowId(7);
    clip.grant(Some(w), 1).unwrap();
    let before = asked();
    let got = clip.read(w, Some(w), 1, Kind::Text).unwrap();
    assert!(matches!(got, Content::Text(t) if t.len() == n / 6 * 5));
    assert!(asked() - before < 256, "{}", asked() - before);
}

/// A flood of grants and refused reads stays within the grant cap.
#[test]
fn a_flood_of_grants_and_reads_holds_a_bounded_few() {
    let mut clip = Clip::new();
    clip.copy("app", Content::Text("x".into()), false).unwrap();
    // Warm the vector up to its cap.
    for i in 0..16u32 {
        clip.grant(Some(WindowId(i)), u64::from(i) + 1).unwrap();
    }
    let before = asked();
    for i in 16..20_000u32 {
        clip.grant(Some(WindowId(i)), u64::from(i) + 1).unwrap();
        let _ = clip.read(WindowId(i + 1), Some(WindowId(i)), 1, Kind::Text);
    }
    assert!(asked() - before < 4096, "{}", asked() - before);
}
