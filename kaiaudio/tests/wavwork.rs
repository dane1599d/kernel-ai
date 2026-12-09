//! Work follows the ceilings and the bytes, not what a header says: a counting
//! allocator totals what the running thread asks for (per thread, so the test
//! harness's own threads cannot add to it).

mod common;

use common::signal;
use common::wav::*;
use kaiaudio::{Error, Limits, decode};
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
        ASKED.with(|a| a.set(a.get() + n.saturating_sub(l.size())));
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

fn counted<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let before = ASKED.with(Cell::get);
    let out = f();
    (out, ASKED.with(Cell::get) - before)
}

#[test]
fn a_good_file_costs_its_samples_and_a_little() {
    let pcm = signal(48_000, 2, 16);
    let w = wave_of(&Fmt::pcm(48_000, 16, 2), &pcm_bytes(&pcm, 16, false), false);
    let (a, asked) = counted(|| decode(&w, &Limits::default()).unwrap());
    assert_eq!(a.samples.len(), 96_000);
    assert_eq!(
        asked,
        96_000 * 4,
        "one reservation for the samples, nothing else"
    );
    let ai = aiff(
        &[
            chunk(b"COMM", &comm(2, 48_000, 16, ext80(48_000.0), None), true),
            chunk(b"SSND", &ssnd(0, &aiff_bytes(&pcm, 16, false)), true),
        ],
        false,
    );
    let (a, asked) = counted(|| decode(&ai, &Limits::default()).unwrap());
    assert_eq!(a.samples, pcm);
    assert_eq!(asked, 96_000 * 4);
}

#[test]
fn lying_sizes_cost_nothing() {
    let f = Fmt::pcm(48_000, 16, 2);
    // RF64 saying 2^40 bytes of data in a few hundred bytes.
    let r = Rf64 {
        riff: None,
        data: Some(1 << 40),
        samples: Some(1 << 38),
        table: vec![],
        data_field: u32::MAX,
    };
    let file = rf64(&f, &[0; 400], &r);
    let (e, asked) = counted(|| decode(&file, &Limits::default()).unwrap_err());
    assert_eq!(e, Error::Truncated);
    assert_eq!(asked, 0);
    // AIFF: 2^32 frames of 8 channels.
    let ai = aiff(
        &[
            chunk(b"COMM", &comm(8, u32::MAX, 32, ext80(48_000.0), None), true),
            chunk(b"SSND", &ssnd(0, &[0; 64]), true),
        ],
        false,
    );
    let open = Limits {
        max_samples: u64::MAX,
        ..Limits::default()
    };
    let (e, asked) = counted(|| decode(&ai, &open).unwrap_err());
    assert_eq!((e, asked), (Error::Truncated, 0));
    let (e, asked) = counted(|| decode(&ai, &Limits::default()).unwrap_err());
    assert_eq!((e, asked), (Error::TooBig("total samples"), 0));
    // A data chunk of 1 GiB that the file does not hold.
    let mut w = wave_of(&f, &[0; 16], false);
    let at = w.windows(4).position(|x| x == b"data").unwrap() + 4;
    w[at..at + 4].copy_from_slice(&(1u32 << 30).to_le_bytes());
    let (e, asked) = counted(|| decode(&w, &Limits::default()).unwrap_err());
    assert_eq!((e, asked), (Error::Truncated, 0));
}

#[test]
fn a_flood_of_tags_keeps_to_the_tag_ceiling() {
    let f = Fmt::pcm(8_000, 16, 1);
    let items: Vec<(&[u8; 4], &str)> = (0..50_000).map(|_| (b"ICMT", "a comment")).collect();
    let w = wave(
        &[
            chunk(b"fmt ", &f.body(false), false),
            info(&items, false),
            chunk(b"data", &[0, 0], false),
        ],
        false,
    );
    let (a, asked) = counted(|| decode(&w, &Limits::default()).unwrap());
    assert_eq!(a.tags.len(), 1000);
    // 1000 tags of a key and a value, and the list's doubling; not 50,000.
    assert!(asked < 1000 * 128, "{asked}");
    // A tag longer than the ceiling is never copied.
    let long = "x".repeat(100_000);
    let w = wave(
        &[
            chunk(b"fmt ", &f.body(false), false),
            info(&[(b"INAM", long.as_str())], false),
            chunk(b"data", &[0, 0], false),
        ],
        false,
    );
    let (a, asked) = counted(|| decode(&w, &Limits::default()).unwrap());
    assert!(a.tags.is_empty());
    assert!(asked < 1024, "{asked}");
}
