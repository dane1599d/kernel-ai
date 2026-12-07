//! Work follows the ceilings, not what the file says: a counting allocator
//! totals every byte asked for while hostile blocks are read. The tests take
//! turns so nothing else allocates while one counts.

mod common;
use common::*;
use kaiexif::{Limits, find, parse_tiff};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

struct Counting;
static ASKED: AtomicUsize = AtomicUsize::new(0);
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ASKED.fetch_add(l.size(), Ordering::Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        ASKED.fetch_add(n.saturating_sub(l.size()), Ordering::Relaxed);
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

fn counted<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let before = ASKED.load(Ordering::Relaxed);
    let out = f();
    (out, ASKED.load(Ordering::Relaxed) - before)
}

fn w32(v: u32) -> [u8; 4] {
    v.to_le_bytes()
}

/// A little-endian entry.
fn ent(tag: u16, ty: u16, count: u32, field: u32) -> Vec<u8> {
    let mut v = tag.to_le_bytes().to_vec();
    v.extend(ty.to_le_bytes());
    v.extend(w32(count));
    v.extend(w32(field));
    v
}

/// IFD0 of `n` entries from `make`, then `ifds - 1` more IFDs of the same,
/// each reached by the last one's Exif pointer.
fn heavy(ifds: usize, n: usize, make: impl Fn(usize) -> Vec<u8>) -> Vec<u8> {
    let each = 2 + 12 * n + 4;
    let mut out = b"II*\0\x08\0\0\0".to_vec();
    for i in 0..ifds {
        out.extend((n as u16).to_le_bytes());
        for k in 0..n {
            // The last entry points on; the rest are what `make` says.
            if k + 1 == n && i + 1 < ifds {
                out.extend(ent(0x8769, 4, 1, (8 + each * (i + 1)) as u32));
            } else {
                out.extend(make(k));
            }
        }
        out.extend(w32(0));
    }
    out
}

const SLACK: usize = 16 << 10;

#[test]
fn full_ifds_of_big_values_cost_little() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let lim = Limits {
        max_ifds: 16,
        max_entries: 1024,
        max_depth: 20,
        ..Limits::DEFAULT
    };
    // Each IFD has 1,023 Make tags pointing at a 1,000-byte string: only the
    // first is read, the rest cost nothing.
    let mut b = heavy(16, 1024, |_| ent(0x010f, 2, 1000, 0));
    let text_at = b.len() as u32;
    b.extend(vec![b'a'; 1000]);
    for i in 0..16 {
        let at = 8 + (2 + 12 * 1024 + 4) * i + 2;
        for k in 0..1023 {
            let o = at + 12 * k + 8;
            b[o..o + 4].copy_from_slice(&w32(text_at));
        }
    }
    let (got, bytes) = counted(|| parse_tiff(&b, &lim));
    let x = got.unwrap();
    assert_eq!(x.make.map(|m| m.len()), Some(1000));
    assert!(bytes <= SLACK, "{bytes}");
    // The same when every one of them is unusable: nothing is kept either.
    let mut bad = b.clone();
    bad[text_at as usize + 500] = 1;
    let (got, bytes) = counted(|| parse_tiff(&bad, &lim));
    assert_eq!(got.unwrap().make, None);
    assert!(bytes <= SLACK, "{bytes}");
}

#[test]
fn a_flood_of_pointers_is_followed_once() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    // 1,024 Exif pointers to 1,024 places in IFD0, and GPS ones too.
    let b = heavy(1, 1024, |k| {
        ent(
            if k % 2 == 0 { 0x8769 } else { 0x8825 },
            4,
            1,
            8 + k as u32 * 12,
        )
    });
    let (got, bytes) = counted(|| parse_tiff(&b, &Limits::DEFAULT));
    let x = got.unwrap();
    assert!(x.skipped >= 1020, "{}", x.skipped);
    assert!(bytes <= SLACK, "{bytes}");
}

#[test]
fn finding_a_block_costs_nothing_and_reads_only_headers() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    // 8 MiB of empty JPEG segments, then the Exif: linear, no allocation.
    let block = tiff(
        true,
        &Parts {
            ifd0: vec![e(0x0112, V::Short(vec![6]))],
            ..Parts::default()
        },
    );
    let mut f = vec![0xff, 0xd8];
    for _ in 0..(8 << 20) / 4 {
        f.extend([0xff, 0xdb, 0, 2]);
    }
    let at = f.len() + 10;
    f.extend([0xff, 0xe1]);
    f.extend(((block.len() + 8) as u16).to_be_bytes());
    f.extend(b"Exif\0\0");
    f.extend(&block);
    let start = Instant::now();
    let (got, bytes) = counted(|| find(&f, &Limits::DEFAULT));
    assert_eq!(got.unwrap(), Some(at..at + block.len()));
    assert_eq!(bytes, 0);
    assert!(start.elapsed().as_secs() < 10);
    // The same through fill bytes: a run of 0xFF is passed over once.
    let mut fill = vec![0xff, 0xd8];
    fill.extend(vec![0xff; 8 << 20]);
    fill.extend([0xd9]);
    let (got, bytes) = counted(|| find(&fill, &Limits::DEFAULT));
    assert_eq!(got.unwrap(), None);
    assert_eq!(bytes, 0);
    // PNG chunks of no data: 12 bytes each.
    let mut p = b"\x89PNG\r\n\x1a\n".to_vec();
    for _ in 0..(8 << 20) / 12 {
        p.extend([0, 0, 0, 0, b't', b'E', b'X', b't', 0, 0, 0, 0]);
    }
    let (got, bytes) = counted(|| find(&p, &Limits::DEFAULT));
    assert_eq!(got.unwrap(), None);
    assert_eq!(bytes, 0);
}

#[test]
fn a_loop_of_ifds_and_a_full_walk_are_quick() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let start = Instant::now();
    let lim = Limits {
        max_ifds: 16,
        max_entries: 1024,
        max_depth: 20,
        ..Limits::DEFAULT
    };
    // 16 IFDs of 1,024 entries that are all tags to read.
    let b = heavy(16, 1024, |k| ent(0x0112, 3, 1, (k % 8 + 1) as u32));
    for _ in 0..200 {
        let _ = parse_tiff(&b, &lim);
    }
    assert!(start.elapsed().as_secs() < 30);
}

#[test]
fn a_flood_of_well_formed_but_wrong_dates_allocates_nothing() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    // 1,024 copies of a 1,000-byte string that is text but not a date: it is
    // looked at once, borrowed, and nothing is kept.
    let at = (8 + 2 + 12 * 1024 + 4) as u32;
    let mut b = heavy(1, 1024, |_| ent(0x0132, 2, 1000, at));
    b.extend(vec![b'1'; 1000]);
    let lim = Limits {
        max_text: 4096,
        ..Limits::DEFAULT
    };
    let (got, bytes) = counted(|| parse_tiff(&b, &lim));
    let x = got.unwrap();
    assert_eq!((x.date_time, x.skipped), (None, 1));
    assert!(bytes <= 1024, "{bytes}");
}
