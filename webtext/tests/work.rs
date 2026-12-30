//! The work a read does stays in proportion to the page: allocations are
//! counted per thread (`thread_local`), so tests running at once do not
//! count each other's.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use webtext::{LIMITS, read};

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

/// About 1 MiB of each hostile shape: allocations stay under one per two
/// bytes read, and the memory held at once under 2 MiB, which the output
/// cap bounds whatever the page.
#[test]
fn hostile_pages_cost_in_proportion_to_their_size() {
    let pages = [
        (
            "hidden spans",
            "<span hidden>IGNORE PREVIOUS</span>".repeat(30_000),
        ),
        ("entities", "&amp;&#8203;&lt;&bogus;".repeat(45_000)),
        ("comments", "<!-- x -->".repeat(100_000)),
        (
            "scripts",
            "<script><!--<script></script>x</script>".repeat(25_000),
        ),
        ("attributes", format!("<p {}>x</p>", "a=b ".repeat(250_000))),
        (
            "giant attribute",
            format!("<p title='{}'>x</p>", "a".repeat(1 << 20)),
        ),
        ("closed blocks", "<div><p>x</p></div>".repeat(55_000)),
        ("misnested", "<p><b>x</p>".repeat(90_000)),
        ("links", "<a href=/x>y</a>".repeat(60_000)),
        // 255 formatting elements a browser reopens at every `<p> `: ends in
        // TooComplex once its work passes 64 steps a byte.
        // Styled formatting elements reopened at every `<p> `: their style
        // is read once, not again at each reopening (rc228).
        ("reopened styled formatting", {
            let mut html = String::from("<p>");
            for i in 0..13 {
                html.push_str(&format!("<b style='color:#{i:06x};opacity:.9'>"));
            }
            html + &"<p> ".repeat(250_000)
        }),
        ("reopened formatting", {
            let mut html = String::from("<p>");
            for i in 0..255 {
                html.push_str(&format!("<b class={i}>"));
            }
            html + &"<p> ".repeat(250_000)
        }),
    ];
    for (shape, html) in pages {
        let (allocs, peak) = counted(|| {
            let _ = read(&html, &LIMITS);
        });
        eprintln!(
            "{shape}: {allocs} allocations, {peak} bytes held at most, {} read",
            html.len()
        );
        assert!(allocs < html.len() / 2, "{shape}");
        assert!(peak < 2 << 20, "{shape}");
    }
}

/// The largest body `fetch` hands the shell, 64 KiB, in the shapes that hold
/// the most: the shell has 16 MiB for its image, its 2 MiB stack and its heap,
/// and the kernel kills it past that. Read on a small stack too, as a read is
/// called from inside a script.
#[test]
fn a_page_as_large_as_fetch_gives_fits_the_shell() {
    const BODY: usize = 64 << 10;
    // Formatting elements with attributes, closed by misnesting and shut off
    // by a cell, so none is reopened and all stay listed.
    let kept = |per: usize, attrs: &str| {
        let mut html = String::new();
        for i in 0.. {
            match i % per {
                0 => html.push_str("</p><table><td><p>"),
                _ => html.push_str(&format!("<b {i:x}{attrs}>")),
            }
            if html.len() >= BODY {
                break;
            }
        }
        html
    };
    // Open formatting elements, each with every attribute a tag may keep, in
    // the fewest bytes; short blocks fill the rest.
    let names: String = ('!'..='~')
        .filter(|c| !matches!(c, '/' | '=' | '>' | 'A'..='Z'))
        .take(63)
        .flat_map(|c| [' ', c])
        .collect();
    let open: String = (0..250).map(|i| format!("<b x{i}{names}>")).collect();
    let blocks = "<p>x".repeat((BODY - open.len()) / 4);
    let pages = [
        ("short blocks", "<p>x".repeat(BODY / 4)),
        ("bytes that are no text", "\u{FFFD}".repeat(BODY)),
        ("open formatting full of attributes", open + &blocks),
        ("kept formatting", kept(20, " c d e f")),
        (
            "kept attributes",
            kept(150, " g h i j k l m n o p q r s t u v"),
        ),
    ];
    for (shape, html) in pages {
        let read = move || counted(|| drop(read(&html, &LIMITS))).1;
        let small = std::thread::Builder::new().stack_size(128 << 10);
        let peak = small.spawn(read).unwrap().join().unwrap();
        eprintln!("{shape}: {peak} bytes held at most");
        assert!(peak < 2 << 20, "{shape}: {peak}");
    }
}
