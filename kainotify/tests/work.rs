//! Memory follows the caps, not the input: a counting allocator totals what
//! the running thread asks for.

use kainotify::{Centre, Error, MAX_BODY, MAX_TITLE, Post};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;
thread_local! {
    static ASKED: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ASKED.with(|a| a.set(a.get() + l.size()));
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        ASKED.with(|a| a.set(a.get() + n));
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

fn asked() -> usize {
    ASKED.with(Cell::get)
}

/// A 1 MB title and a 1 MB body cost what their caps do (4 bytes a character at
/// most, with the vector's doubling), nothing near a megabyte each.
#[test]
fn a_huge_post_costs_its_caps() {
    let title = "t".repeat(1 << 20);
    let body = "b".repeat(1 << 20);
    let mut c = Centre::new();
    let before = asked();
    c.post(
        "app",
        Post {
            title: &title,
            body: &body,
        },
        0,
    )
    .unwrap();
    let cost = asked() - before;
    assert!(cost < 16 * (MAX_TITLE + MAX_BODY), "{cost}");
}

/// A refused post makes nothing but a few small checks.
#[test]
fn a_refused_post_costs_nothing_much() {
    let body = "b".repeat(1 << 20);
    let mut c = Centre::new();
    c.set_enabled("off", false).unwrap();
    let before = asked();
    assert_eq!(
        c.post(
            "off",
            Post {
                title: "x",
                body: &body
            },
            0
        ),
        Err(Error::Off)
    );
    assert_eq!(
        c.post(
            "BAD",
            Post {
                title: "x",
                body: &body
            },
            0
        ),
        Err(Error::Badge)
    );
    assert_eq!(
        c.post(
            "a",
            Post {
                title: "\n",
                body: &body
            },
            0
        ),
        Err(Error::Title)
    );
    assert!(asked() - before < 256, "{}", asked() - before);
    // A post past the rate does not build its body either.
    for i in 0..5 {
        c.post(
            "a",
            Post {
                title: "x",
                body: "",
            },
            i,
        )
        .unwrap();
    }
    let before = asked();
    assert_eq!(
        c.post(
            "a",
            Post {
                title: "x",
                body: &body
            },
            6
        ),
        Err(Error::Rate)
    );
    assert!(asked() - before < 256, "{}", asked() - before);
}

/// A long flood holds the caps: the allocator is asked for a bounded amount per
/// post, and what is held does not grow.
#[test]
fn a_flood_holds_the_caps() {
    let mut c = Centre::new();
    let before = asked();
    for i in 0..50_000u64 {
        let _ = c.post(
            "spam",
            Post {
                title: "title",
                body: "body body",
            },
            i / 10,
        );
        let _ = c.post(
            "mail",
            Post {
                title: "title",
                body: "body body",
            },
            i * 10_000,
        );
    }
    assert!(c.held().len() <= kainotify::TOTAL);
    // Each accepted post is a title, a body and an app id of a few dozen bytes.
    assert!(asked() - before < 100_000 * 512, "{}", asked() - before);
}
