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
    /// The first file changed again, as a save does.
    fn touch(&mut self) {
        self.generation += 1;
        self.files[0].2 = self.generation;
    }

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
/// An index file this size leaves room for a batch of 4 MiB of text.
const LOW: usize = 1_200_000;

/// Two index files made by walking small files: one of about `LOW` bytes and
/// one the walk calls full (no room left under `MAX_INDEX`, less its slack),
/// each with the home folder it indexes.
fn images() -> [(Vec<u8>, Home); 2] {
    let disk = Disk {
        keep: true,
        ..Disk::default()
    };
    let (mut search, _) = Search::open(Home::default(), disk, Keyword, Scope::new()).unwrap();
    let mut low = None;
    while !search.full() {
        search.files_mut().add(2, 64 * 1024);
        search.walk(0).unwrap();
        if low.is_none() && search.store().len >= LOW {
            low = Some((search.store().bytes.clone(), search.files_mut().clone()));
        }
    }
    let full = (search.store().bytes.clone(), search.files_mut().clone());
    [low.unwrap(), full]
}

/// What a walk held: the index in memory before it, the peak of opening it, the
/// most the walk held above that, what it left behind, and the file's length.
struct Held {
    index: usize,
    opening: usize,
    peak: usize,
    left: usize,
    file: usize,
    /// The most a walk held once the first two had settled and nothing had
    /// changed.
    again: usize,
}

/// A walk of `count` new files of `size` bytes (or, with none, of the first
/// file changed again) over `image`, opened afresh.
fn measure(image: &(Vec<u8>, Home), count: usize, size: usize) -> Held {
    let (bytes, home) = image;
    let mut home = home.clone();
    let disk = Disk {
        bytes: bytes.clone(),
        len: bytes.len(),
        keep: false,
    };
    let before = live();
    let base = reset();
    let (mut search, _) = Search::open(home.clone(), disk, Keyword, Scope::new()).unwrap();
    let opening = peak_above(base);
    search.store_mut().bytes = Vec::new();
    let index = live() - before;
    match count {
        0 => search.files_mut().touch(),
        _ => search.files_mut().add(count, size),
    }
    home = Home::default();
    let _ = home;
    let base = reset();
    let walked = search.walk(0).unwrap();
    let Walked::Indexed {
        files,
        removed,
        unindexed,
        ..
    } = walked
    else {
        panic!("{walked:?}");
    };
    // Every new file was read and indexed, or left out for want of room (and
    // the image's own left-out files are tried again); the old ones were kept.
    assert_eq!(removed, 0);
    assert!(files + unindexed >= count.max(1), "{walked:?}");
    let (peak, left, file) = (
        peak_above(base),
        live().saturating_sub(base),
        search.store().len,
    );
    // The files left out are not read again while nothing has changed.
    search.walk(1).unwrap();
    // The room the first walk made (it wrote the file anew) may take another
    // file; the walk after that finds the room as it is.
    let base = reset();
    search.walk(2).unwrap();
    Held {
        index,
        opening,
        peak,
        left,
        file,
        again: peak_above(base),
    }
}

/// What the walks below may hold at their peak, by the figures measured, with a
/// quarter and more to spare, in MiB. A change that makes a batch, a rewrite or
/// an open hold more fails here, and the figure to raise is a decision.
const OPEN_PEAK: usize = 44;
/// An index in memory is about three times its file: the file is kept under
/// `MAX_INDEX` (less its slack), so this holds it.
const RESIDENT: usize = 32;
const REWRITE_ALONE: usize = 11;
/// Read, prepared, and then refused for want of room: nothing is left of it.
const REFUSED_FILE: usize = 33;
const NOTHING_NEW: usize = 11;
const SMALL_FILES: usize = 11;
const BATCH_OF_TEXT: usize = 62;
const LARGEST_FILE: usize = 64;

#[test]
fn the_walks_peak_memory_stays_within_its_bounds() {
    let [low, full] = images();
    assert!(
        low.0.len() >= LOW && low.0.len() < 2 * MIB,
        "{}",
        low.0.len()
    );
    assert!(full.0.len() < 8 * MIB, "{}", full.0.len());
    let mut report = String::new();
    let mut at = |name: &str, image: &(Vec<u8>, Home), count: usize, size: usize, bound: usize| {
        let held = measure(image, count, size);
        let kib = |bytes: usize| bytes / 1024;
        report.push_str(&std::format!(
            "{name}: file {} KiB, index in memory {} KiB, open peak {} KiB, walk peak +{} KiB (bound {} MiB), left +{} KiB, file after {} KiB, second walk +{} KiB\n",
            kib(image.0.len()),
            kib(held.index),
            kib(held.opening),
            kib(held.peak),
            bound,
            kib(held.left),
            kib(held.file),
            kib(held.again)
        ));
        assert!(
            held.opening <= OPEN_PEAK * MIB,
            "opening held {} bytes",
            held.opening
        );
        assert!(
            held.peak <= bound * MIB,
            "{name}: the walk held {} bytes",
            held.peak
        );
        assert!(
            held.again <= NOTHING_NEW * MIB,
            "{name}: a walk with nothing new held {} bytes",
            held.again
        );
        assert!(
            held.file <= 8 * MIB,
            "{name}: the file is {} bytes",
            held.file
        );
        assert!(
            held.index + held.left <= RESIDENT * MIB,
            "{name}: {} bytes in memory",
            held.index + held.left
        );
    };
    at(
        "a full index, a file changed (a rewrite alone)",
        &full,
        0,
        0,
        REWRITE_ALONE,
    );
    at(
        "a full index, a file of 4 MiB (read, then refused)",
        &full,
        1,
        4 * MIB,
        REFUSED_FILE,
    );
    at(
        "a full index, 16 files of 256 KiB",
        &full,
        16,
        256 * 1024,
        NOTHING_NEW,
    );
    at(
        "a low index, 16 files of 64 KiB",
        &low,
        16,
        64 * 1024,
        SMALL_FILES,
    );
    at(
        "a low index, 16 files of 256 KiB (4 MiB of text)",
        &low,
        16,
        256 * 1024,
        BATCH_OF_TEXT,
    );
    at(
        "a low index, one file of 4 MiB",
        &low,
        1,
        4 * MIB,
        LARGEST_FILE,
    );
    at(
        "a low index, 4 files of 4 MiB",
        &low,
        4,
        4 * MIB,
        LARGEST_FILE,
    );
    std::eprintln!("{report}");
}
