//! Memory follows the output, not the input: a counting allocator totals every
//! byte the running thread asks for.

use kaithumb::wallpaper::{Mode, Screen, wallpaper};
use kaithumb::{Limits, Source, thumbnail};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;
thread_local! {
    /// Bytes this thread holds now, and the most it has held since reset.
    static LIVE: Cell<usize> = const { Cell::new(0) };
    static PEAK: Cell<usize> = const { Cell::new(0) };
}

fn grow(n: usize) {
    LIVE.with(|l| l.set(l.get() + n));
    PEAK.with(|p| p.set(p.get().max(LIVE.with(Cell::get))));
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        grow(l.size());
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.with(|v| v.set(v.get().saturating_sub(l.size())));
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        LIVE.with(|v| v.set(v.get().saturating_sub(l.size())));
        grow(n);
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

#[test]
fn a_big_picture_holds_its_thumbnail_and_a_few_rows_at_most() {
    let (w, h) = (4096u32, 3072u32);
    let px = vec![90u8; (w * h * 4) as usize];
    let s = Source {
        width: w,
        height: h,
        rgba: &px,
    };
    let (live, _) = (
        LIVE.with(Cell::get),
        PEAK.with(|p| p.set(LIVE.with(Cell::get))),
    );
    // Turned a quarter: the source is read through the turn, never copied.
    let t = thumbnail(
        &s,
        kaithumb::Orientation::from_code(6),
        None,
        (200, 200),
        &Limits::default(),
    )
    .unwrap();
    let peak = PEAK.with(Cell::get) - live;
    assert_eq!((t.width, t.height), (150, 200));
    // The output is 120 KB; a box row is at most 2 x 150 pixels of 16 bytes,
    // and two are kept. Keeping every row (200 of them) would pass 1 MB.
    assert!(peak < t.rgba.len() + 64 * 1024, "{peak}");
    // A thin strip: rows follow the output, not the 16384 columns.
    let strip = vec![50u8; 16_384 * 4];
    let s = Source {
        width: 16_384,
        height: 1,
        rgba: &strip,
    };
    let live = LIVE.with(Cell::get);
    PEAK.with(|p| p.set(live));
    let t = thumbnail(&s, None, None, (64, 64), &Limits::default()).unwrap();
    let peak = PEAK.with(Cell::get) - live;
    assert!(peak < t.rgba.len() + 16 * 1024, "{peak}");
}

/// Two 4K screens side by side: the outputs are 33,177,600 bytes each
/// (66,355,200 together), and while they are made a mode holds, beyond the
/// outputs, no more than a pair of box rows and the taps for one screen (about
/// 40 bytes a column and a row: 0.2 MB at 4K); `Tile` also holds its tile, which
/// is at most one screen's output. The counters are per thread.
#[test]
fn two_4k_screens_hold_their_outputs_and_little_else() {
    let (w, h) = (1920u32, 1080u32);
    let px = vec![90u8; (w * h * 4) as usize];
    let s = Source {
        width: w,
        height: h,
        rgba: &px,
    };
    let screens = [
        Screen {
            x: 0,
            y: 0,
            w: 3840,
            h: 2160,
            scale: 120,
        },
        Screen {
            x: 3840,
            y: 0,
            w: 3840,
            h: 2160,
            scale: 120,
        },
    ];
    let outputs = 2 * 3840 * 2160 * 4;
    for (mode, extra) in [
        (Mode::Fill, 1 << 20),
        (Mode::Stretch, 1 << 20),
        (Mode::Span, 1 << 20),
        (Mode::Fit([1, 2, 3, 255]), 1 << 20),
        // 1920 x 1080 at its own size, centred: only that part is read.
        (Mode::Center([1, 2, 3, 255]), 1 << 20),
        // The tile is the whole picture (1920 x 1080, 8.3 MB) before it is repeated.
        (Mode::Tile, 3840 * 2160 * 4 / 2 + (1 << 20)),
    ] {
        let live = LIVE.with(Cell::get);
        PEAK.with(|p| p.set(live));
        let t = wallpaper(&s, None, None, mode, &screens, &Limits::default()).unwrap();
        let peak = PEAK.with(Cell::get) - live;
        assert_eq!(t.iter().map(|t| t.rgba.len()).sum::<usize>(), outputs);
        assert!(peak >= outputs, "{mode:?}: {peak}");
        assert!(
            peak < outputs + extra,
            "{mode:?}: peak {peak}, outputs {outputs}"
        );
        drop(t);
        // Everything is given back (the harness may keep a few bytes of its own).
        assert!(LIVE.with(Cell::get) < live + 1024, "{mode:?} kept memory");
    }
}

/// A refused call has made nothing: the allocator sees almost nothing.
#[test]
fn a_refused_wallpaper_holds_nothing() {
    let px = vec![90u8; 4 * 4 * 4];
    let s = Source {
        width: 4,
        height: 4,
        rgba: &px,
    };
    let live = LIVE.with(Cell::get);
    PEAK.with(|p| p.set(live));
    let huge = [Screen {
        x: 0,
        y: 0,
        w: 16_384,
        h: 16_384,
        scale: 120,
    }];
    assert!(wallpaper(&s, None, None, Mode::Fill, &huge, &Limits::default()).is_err());
    let overlapping = [
        Screen {
            x: 0,
            y: 0,
            w: 1000,
            h: 1000,
            scale: 120,
        },
        Screen {
            x: 10,
            y: 10,
            w: 1000,
            h: 1000,
            scale: 120,
        },
    ];
    assert!(wallpaper(&s, None, None, Mode::Span, &overlapping, &Limits::default()).is_err());
    assert!(PEAK.with(Cell::get) - live < 1024);
}
