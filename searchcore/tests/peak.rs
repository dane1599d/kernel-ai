//! How much memory the walk holds at its peak, counted by a global allocator
//! (this file is its own test binary, with one test, so nothing else
//! allocates beside it). Measured: an index at its read cap; a walk of
//! many small files with that index (compaction runs); one file at
//! `MAX_FILE`; and a batch of files that are all `MAX_FILE` and all new words,
//! the worst case; a walk of several of those is one batch each (`BATCH_TEXT`),
//! so what it holds beyond what it adds to the index stays the same.

extern crate std;

use searchcore::{Changed, Changes, Files, Models, Search, Store, Walked};
use semindex::Scope;
use std::alloc::{GlobalAlloc, Layout, System};
use std::string::String;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::vec::Vec;

struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let live = LIVE.fetch_add(layout.size(), Relaxed) + layout.size();
        PEAK.fetch_max(live, Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new: usize) -> *mut u8 {
        let live = LIVE.fetch_add(new, Relaxed) + new;
        PEAK.fetch_max(live, Relaxed);
        LIVE.fetch_sub(layout.size(), Relaxed);
        unsafe { System.realloc(ptr, layout, new) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// Bytes live now, and the most any moment held since [`reset`].
fn live() -> usize {
    LIVE.load(Relaxed)
}

fn reset() -> usize {
    PEAK.store(live(), Relaxed);
    live()
}

fn peak_above(base: usize) -> usize {
    PEAK.load(Relaxed).saturating_sub(base)
}

/// Files made as they are read: word `k` of file `n` is unique, so a file has
/// the most distinct terms its size can hold.
#[derive(Clone, Default)]
struct Home {
    /// `(object, size, changed)`.
    files: Vec<(u64, usize, u64)>,
    generation: u64,
}

impl Home {
    fn add(&mut self, count: usize, size: usize) {
        self.generation += 1;
        for _ in 0..count {
            let object = self.files.len() as u64 + 2;
            self.files.push((object, size, self.generation));
        }
    }
}

fn text(object: u64, size: usize) -> Vec<u8> {
    let mut out = String::with_capacity(size + 16);
    let mut k = 0u64;
    while out.len() < size {
        out.push_str(&std::format!("w{object:x}x{k:x} "));
        k += 1;
    }
    out.truncate(size);
    out.into_bytes()
}

impl Home {
    fn rows(&self, keep: impl Fn(u64) -> bool) -> Vec<Changed> {
        self.files
            .iter()
            .filter(|(_, _, changed)| keep(*changed))
            .map(|&(object, size, changed)| Changed {
                stat: fsproto::Stat {
                    kind: fsproto::Kind::File,
                    object,
                    size: size as u64,
                    mtime: changed * 1_000,
                    crtime: 0,
                    changed,
                },
                path: Some(std::format!("/home/user/f{object}.txt")),
            })
            .collect()
    }
}

impl Files for Home {
    fn changes(&mut self, since: u64) -> Result<Changes, String> {
        let rows = self.rows(|changed| changed > since);
        Ok(Changes {
            rows,
            generation: self.generation,
            fallbacks: 0,
            truncated: false,
        })
    }

    fn read(&mut self, path: &str, _: u64) -> Result<Vec<u8>, String> {
        let object: u64 = path
            .trim_start_matches("/home/user/f")
            .trim_end_matches(".txt")
            .parse()
            .unwrap();
        let (_, size, _) = self.files.iter().find(|f| f.0 == object).unwrap();
        Ok(text(object, *size))
    }

    fn files_under(&mut self, _: &str) -> Result<Vec<Changed>, String> {
        Ok(self.rows(|_| true))
    }

    fn present(&mut self, _: &str) -> Result<bool, String> {
        Ok(true)
    }
}

/// The index file: kept when `keep`, else only its length is (the real one is
/// on a volume, not in this process).
#[derive(Default)]
struct Disk {
    bytes: Vec<u8>,
    len: usize,
    keep: bool,
}

impl Store for Disk {
    fn load(&mut self) -> Result<Vec<u8>, String> {
        Ok(self.bytes.clone())
    }
    fn truncate(&mut self, len: usize) -> Result<(), String> {
        self.bytes.truncate(len);
        self.len = len;
        Ok(())
    }
    fn append(&mut self, bytes: &[u8]) -> Result<(), String> {
        if self.keep {
            self.bytes.extend_from_slice(bytes);
        }
        self.len += bytes.len();
        Ok(())
    }
    fn replace(&mut self, bytes: &[u8]) -> Result<(), String> {
        if self.keep {
            self.bytes = bytes.to_vec();
        }
        self.len = bytes.len();
        Ok(())
    }
}

struct Keyword;

impl Models for Keyword {
    fn id(&self) -> Option<semindex::EmbedderId> {
        None
    }
    fn room(&self) -> bool {
        false
    }
    fn load(&mut self) -> Result<std::boxed::Box<dyn semindex::Embedder>, String> {
        Err(String::from("no model"))
    }
}

const MIB: usize = 1 << 20;
/// What the index's file is built up to before the walks below are measured:
/// near its read cap (`MAX_INDEX`, 8 MiB).
const FULL: usize = 7_400_000;

/// An index file near its read cap, made by walking small files.
fn full_image() -> (Vec<u8>, Home) {
    let disk = Disk {
        keep: true,
        ..Disk::default()
    };
    let (mut search, _) = Search::open(Home::default(), disk, Keyword, Scope::new()).unwrap();
    while search.store().len < FULL {
        search.files_mut().add(2, 64 * 1024);
        search.walk(0).unwrap();
    }
    (search.store().bytes.clone(), search.files_mut().clone())
}

/// A walk of `count` new files of `size` bytes over the full index, opened
/// afresh: the index's own bytes, and the most the walk held above them.
fn measure(image: &[u8], full: &Home, count: usize, size: usize) -> (usize, usize, usize, usize) {
    let disk = Disk {
        bytes: image.to_vec(),
        len: image.len(),
        keep: false,
    };
    let home = full.clone();
    let before = live();
    let base = reset();
    let (mut search, _) = Search::open(home, disk, Keyword, Scope::new()).unwrap();
    let opening = peak_above(base);
    search.store_mut().bytes = Vec::new();
    let held = live() - before;
    // Only the files this walk adds are new to it.
    search.files_mut().add(count, size);
    let base = reset();
    let walked = search.walk(0).unwrap();
    // The new files were read and indexed, and the old ones kept.
    let Walked::Indexed { files, removed, .. } = walked else {
        panic!("{walked:?}");
    };
    assert_eq!((files, removed), (count, 0));
    let peak = peak_above(base);
    let grew = live().saturating_sub(base);
    (held, opening, peak, grew)
}

/// What the walks below may hold at their peak, by the figures measured
/// (index file at 7.5 MB: 20 MiB in memory, a walk's own peak above that), with
/// a quarter and more to spare, in MiB. A change that makes a batch, a rewrite
/// or an open hold more fails here, and the figure to raise is a decision.
const OPEN_PEAK: usize = 48;
const REWRITE_ALONE: usize = 12;
const SMALL_FILES: usize = 48;
const BATCH_OF_TEXT: usize = 72;
const LARGEST_FILE: usize = 72;

#[test]
fn the_walks_peak_memory_stays_within_its_bounds() {
    let (image, full) = full_image();
    assert!(
        image.len() > FULL && image.len() < 8 * MIB,
        "{}",
        image.len()
    );
    let mut report = String::new();
    let mut at = |name: &str, count: usize, size: usize, bound: usize| {
        let (held, opening, peak, grew) = measure(&image, &full, count, size);
        let kib = |bytes: usize| bytes / 1024;
        report.push_str(&std::format!(
            "{name}: index in memory {} KiB, open peak {} KiB, walk peak +{} KiB (bound {} MiB), left +{} KiB\n",
            kib(held),
            kib(opening),
            kib(peak),
            bound,
            kib(grew)
        ));
        assert!(opening <= OPEN_PEAK * MIB, "opening held {opening} bytes");
        assert!(peak <= bound * MIB, "{name}: the walk held {peak} bytes");
    };
    at(
        "one file of 1 KiB (a rewrite alone)",
        1,
        1024,
        REWRITE_ALONE,
    );
    at("16 files of 64 KiB", 16, 64 * 1024, SMALL_FILES);
    at(
        "16 files of 256 KiB (a batch of 4 MiB of text)",
        16,
        256 * 1024,
        BATCH_OF_TEXT,
    );
    at("one file of 4 MiB", 1, 4 * MIB, LARGEST_FILE);
    std::eprintln!("{report}index file {} bytes", image.len());
}
