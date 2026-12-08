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
/// 93 bytes a column and a row at 8K: 0.2 MB at 4K); `Tile` renders its first
/// period into the output and copies it there, so it holds no more. The
/// counters are per thread.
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
            pw: 3840,
            ph: 2160,
        },
        Screen {
            x: 3840,
            y: 0,
            w: 3840,
            h: 2160,
            scale: 120,
            pw: 3840,
            ph: 2160,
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
        // The first period is rendered into the output and copied within it.
        (Mode::Tile, 1 << 20),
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
        pw: 16_384,
        ph: 16_384,
    }];
    assert!(wallpaper(&s, None, None, Mode::Fill, &huge, &Limits::default()).is_err());
    let overlapping = [
        Screen {
            x: 0,
            y: 0,
            w: 1000,
            h: 1000,
            scale: 120,
            pw: 1000,
            ph: 1000,
        },
        Screen {
            x: 10,
            y: 10,
            w: 1000,
            h: 1000,
            scale: 120,
            pw: 1000,
            ph: 1000,
        },
    ];
    assert!(wallpaper(&s, None, None, Mode::Span, &overlapping, &Limits::default()).is_err());
    assert!(PEAK.with(Cell::get) - live < 1024);
}

/// A valid 4K screen first and an over-cap one second: refused before a pixel
/// of the first is made (the checks are over all the screens, then the work).
#[test]
fn a_valid_screen_first_does_not_make_an_over_cap_call_cost() {
    let px = vec![90u8; 4 * 4 * 4];
    let s = Source {
        width: 4,
        height: 4,
        rgba: &px,
    };
    let four_k = Screen {
        x: 0,
        y: 0,
        w: 3840,
        h: 2160,
        scale: 120,
        pw: 3840,
        ph: 2160,
    };
    let huge = Screen {
        x: 3840,
        y: 0,
        w: 16_384,
        h: 16_384,
        scale: 120,
        pw: 16_384,
        ph: 16_384,
    };
    for mode in [Mode::Fill, Mode::Tile, Mode::Span, Mode::Center([0; 4])] {
        let live = LIVE.with(Cell::get);
        PEAK.with(|p| p.set(live));
        let r = wallpaper(&s, None, None, mode, &[four_k, huge], &Limits::default());
        assert!(r.is_err(), "{mode:?}");
        assert!(
            PEAK.with(Cell::get) - live < 1024,
            "{mode:?} held something"
        );
    }
}

/// A crop of a wide picture reads only the part it shows (and one pixel each
/// side): a 16384 x 4 picture cropped to a 1-pixel-wide band of a tall screen
/// would, if it read the full width, hold a box row of 16384 pixels of 16 bytes
/// (262 KB) twice.
#[test]
fn a_crop_reads_only_the_part_it_shows() {
    let (w, h) = (16_384u32, 4u32);
    let px = vec![120u8; (w * h * 4) as usize];
    let s = Source {
        width: w,
        height: h,
        rgba: &px,
    };
    // 16 x 256 screen: the picture covers it by its height, so a window 4 x 16 /
    // 256 = 0.25 source px wide shows.
    let tall = Screen {
        x: 0,
        y: 0,
        w: 16,
        h: 256,
        scale: 120,
        pw: 16,
        ph: 256,
    };
    let live = LIVE.with(Cell::get);
    PEAK.with(|p| p.set(live));
    let t = wallpaper(&s, None, None, Mode::Fill, &[tall], &Limits::default()).unwrap();
    let peak = PEAK.with(Cell::get) - live;
    assert_eq!(t[0].rgba.len(), 16 * 256 * 4);
    assert!(peak < t[0].rgba.len() + 8 * 1024, "{peak}");
}
