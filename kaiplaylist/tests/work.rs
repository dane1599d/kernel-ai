//! Work follows the ceilings, not what the file says: a counting allocator
//! totals every byte the running thread asks for. It counts per thread, so
//! the harness's own output thread cannot add to a test's total.

use kaiplaylist::*;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::time::Instant;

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

fn l() -> Limits {
    Limits::default()
}

#[test]
fn comments_and_blank_lines_cost_nothing() {
    // 8 MiB of lines that are not entries: no allocation, then the line ceiling.
    let src = "#\n".repeat(4 << 20);
    let start = Instant::now();
    let (r, asked) = counted(|| read_m3u(src.as_bytes(), "", Encoding::Utf8, &l()).map(|_| ()));
    assert_eq!(r, Err(Error::TooBig(Ceiling::Lines)));
    assert_eq!(asked, 0);
    assert!(start.elapsed().as_secs() < 10);
    // Under the line ceiling, 190,000 of them read and allocate only the lists.
    let src = "#c\n\n".repeat(95_000);
    let (r, asked) = counted(|| read_m3u(src.as_bytes(), "", Encoding::Utf8, &l()).unwrap());
    assert!(r.entries.is_empty());
    assert_eq!(asked, 0);
}

#[test]
fn a_flood_of_entries_stops_at_the_entry_ceiling() {
    let src = "a.mp3\n".repeat(150_000);
    let (r, asked) = counted(|| read_m3u(src.as_bytes(), "d", Encoding::Utf8, &l()).map(|_| ()));
    assert_eq!(r, Err(Error::TooBig(Ceiling::Entries)));
    // 20,000 entries of an `Entry`, a short path and the list's doubling.
    assert!(asked < 20_000 * 256, "{asked}");
    // Refused ones are entries too, and cost no path.
    let src = "../a\n".repeat(150_000);
    let (r, asked) = counted(|| read_m3u(src.as_bytes(), "", Encoding::Utf8, &l()).map(|_| ()));
    assert_eq!(r, Err(Error::TooBig(Ceiling::Entries)));
    assert!(asked < 20_000 * 64, "{asked}");
}

#[test]
fn long_resolved_paths_stop_at_the_output_ceiling() {
    let base = "b".repeat(4000);
    let src = "c.mp3\n".repeat(10_000);
    let (r, asked) = counted(|| read_m3u(src.as_bytes(), &base, Encoding::Utf8, &l()).map(|_| ()));
    assert_eq!(r, Err(Error::TooBig(Ceiling::Output)));
    // 16 MiB kept, one path past it, and the list.
    assert!(asked < 24 << 20, "{asked}");
}

#[test]
fn pls_indices_cost_what_the_lines_cost() {
    // 100,000 distinct indices: the first past the ceiling is an error.
    let mut src = String::from("[playlist]\n");
    for i in 1..=100_000 {
        src.push_str(&format!("File{i}=a\n"));
    }
    let (r, asked) = counted(|| read_pls(src.as_bytes(), "", Encoding::Utf8, &l()).map(|_| ()));
    assert_eq!(r, Err(Error::Index(20_002)));
    assert!(asked < 20_000 * 512, "{asked}");
    // One key over and over stops at the second.
    let src = format!("[playlist]\n{}", "File1=a\n".repeat(100_000));
    let (r, asked) = counted(|| read_pls(src.as_bytes(), "", Encoding::Utf8, &l()).map(|_| ()));
    assert_eq!(r, Err(Error::Duplicate(3)));
    assert!(asked < 1024, "{asked}");
}

#[test]
fn cue_is_bounded_by_its_tracks() {
    // 99 tracks is the most there can be; the sheet and its spans are small.
    let mut src = String::from("FILE a.wav WAVE\n");
    for t in 1..=99 {
        src.push_str(&format!(
            "TRACK {t:02} AUDIO\nINDEX 01 {:02}:00:00\n",
            t - 1
        ));
    }
    let (c, asked) = counted(|| read_cue(src.as_bytes(), "", Encoding::Utf8, &l()).unwrap());
    assert!(asked < 32 << 10, "{asked}");
    let m = Media {
        sample_rate: 44100,
        frames: 44100 * 60 * 100,
    };
    let (s, asked) = counted(|| c.spans(&[m]).unwrap());
    assert_eq!(s.len(), 99);
    assert!(asked < 16 << 10, "{asked}");
    // Past 99 is an error before any more is kept.
    src.push_str("TRACK 100 AUDIO\n");
    assert_eq!(
        read_cue(src.as_bytes(), "", Encoding::Utf8, &l()).map(|_| ()),
        Err(Error::TrackNumber(src.lines().count()))
    );
    // Thousands of FILE lines stop at the entry ceiling.
    let src = "FILE a WAVE\n".repeat(150_000);
    let (r, asked) = counted(|| read_cue(src.as_bytes(), "", Encoding::Utf8, &l()).map(|_| ()));
    assert_eq!(r, Err(Error::TooBig(Ceiling::Entries)));
    assert!(asked < 20_000 * 256, "{asked}");
}

#[test]
fn a_ceiling_is_hit_before_anything_is_allocated() {
    let tight = Limits {
        max_input: 10,
        max_line: 8,
        ..l()
    };
    let big = [b'a'; 11];
    let line = b"[playlist]\nFile1=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n";
    let (r, asked) = counted(|| {
        (
            read_m3u(&big, "", Encoding::Utf8, &tight).map(|_| ()),
            read_pls(&big, "", Encoding::Utf8, &tight).map(|_| ()),
            read_cue(&big, "", Encoding::Utf8, &tight).map(|_| ()),
            read_pls(
                line,
                "",
                Encoding::Utf8,
                &Limits {
                    max_input: 1000,
                    ..tight
                },
            )
            .map(|_| ()),
        )
    });
    let input = Err(Error::TooBig(Ceiling::Input));
    assert_eq!(r, (input, input, input, Err(Error::TooBig(Ceiling::Line))));
    assert_eq!(asked, 0);
}

#[test]
fn a_big_file_of_text_reads_in_time() {
    // 8 MiB of extended M3U: 20,000 entries is the ceiling, the rest is bounded
    // by it, not read on.
    let one = "#EXTINF:123,Some Artist - Some Title\nmusic/some/dir/track.mp3\n";
    let src = one.repeat(8 << 20 >> 6);
    let start = Instant::now();
    let r = read_m3u(src.as_bytes(), "", Encoding::Utf8, &l());
    assert!(start.elapsed().as_secs() < 10);
    assert_eq!(r.map(|_| ()), Err(Error::TooBig(Ceiling::Entries)));
}
