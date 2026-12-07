//! Work follows the ceilings: a counting allocator totals every byte the
//! running thread asks for (per thread, so the harness's output thread cannot
//! add to a test's total).

mod common;
use common::*;
use kaisniff::{Error, Limits, Mime, check_extension, parse_nosniff, refine_zip, sniff};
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

/// A file of 16 MiB that begins as `head`.
fn big(head: &[u8]) -> Vec<u8> {
    let mut v = head.to_vec();
    v.resize(16 << 20, b'a');
    v
}

#[test]
fn sniffing_big_files_reads_a_header_and_allocates_nothing() {
    let heads = [
        png(),
        pdf(),
        webm(),
        mp3_frames(),
        odf("application/vnd.oasis.opendocument.text"),
        ooxml("word"),
        b"plain text".to_vec(),
        vec![0; 10],
    ];
    let start = Instant::now();
    for h in &heads {
        let b = big(h);
        let (v, asked) = counted(|| sniff(&b, None, false, &l()));
        assert!(!v.essence().is_empty());
        assert_eq!(asked, 0);
        let (_, asked) = counted(|| sniff(&b, None, true, &l()));
        assert_eq!(asked, 0);
    }
    assert!(start.elapsed().as_secs() < 20);
    // Binary after the header is not looked at: the header is 1445 bytes.
    let mut b = vec![b'a'; 4 << 20];
    b[2000] = 0;
    assert_eq!(unknown(&b), "text/plain");
    b[1444] = 0;
    assert_eq!(unknown(&b), "application/octet-stream");
}

#[test]
fn a_supplied_type_costs_what_it_parses_to() {
    // A plain one: a few small strings.
    let (v, asked) = counted(|| sniff(&png(), Some(b"image/png"), false, &l()));
    assert_eq!(v.essence(), "image/png");
    assert!(asked < 512, "{asked}");
    // One of the longest and busiest the ceilings allow.
    let mut ct = String::from("a/b");
    while ct.len() < 4000 {
        ct.push_str(&format!(";p{}=\"{}\"", ct.len(), "v".repeat(20)));
    }
    ct.truncate(4090);
    let (m, asked) = counted(|| Mime::parse(ct.as_bytes(), &l()));
    // The busiest is read, and what the cap leaves out is counted.
    let m = m.unwrap();
    assert_eq!(m.params().len(), 64);
    assert!(m.dropped > 0);
    assert!(asked < 64 << 10, "{asked}");
    // One that is too long, or all `;`, costs nothing or the cap.
    let long = vec![b'a'; 8 << 20];
    let (r, asked) = counted(|| Mime::parse(&long, &l()));
    assert_eq!(r, Err(Error::TooLong));
    assert_eq!(asked, 0);
    let p = png();
    let (_, asked) = counted(|| sniff(&p, Some(&long), false, &l()));
    assert_eq!(asked, 0);
    let semis = format!("a/b{}", ";".repeat(4000));
    let (r, asked) = counted(|| Mime::parse(semis.as_bytes(), &l()));
    assert!(r.unwrap().params().is_empty());
    assert!(asked < 512, "{asked}");
    // A flood of repeated names keeps one parameter.
    let rep = format!("a/b{}", ";c=1".repeat(1000));
    let (m, asked) = counted(|| Mime::parse(rep.as_bytes(), &l()).unwrap());
    assert_eq!(m.params().len(), 1);
    assert!(asked < 1024, "{asked}");
}

#[test]
fn the_other_calls_allocate_nothing() {
    let z = ooxml("word");
    let (r, asked) = counted(|| refine_zip(&z, &l()));
    assert!(r.is_some());
    assert_eq!(asked, 0);
    // A long run of entries stops at the ceiling.
    let one = zip_entry("x", b"");
    let run: Vec<u8> = (0..100_000).flat_map(|_| one.clone()).collect();
    let (r, asked) = counted(|| refine_zip(&run, &l()));
    assert_eq!(r, None);
    assert_eq!(asked, 0);
    let name = format!("{}.png", "a".repeat(8 << 20));
    let (_, asked) = counted(|| check_extension(&name, "image/png"));
    assert_eq!(asked, 0);
    let v = vec![b' '; 8 << 20];
    let (r, asked) = counted(|| parse_nosniff(&v));
    assert!(!r);
    assert_eq!(asked, 0);
}

#[test]
fn the_ceilings_are_the_callers() {
    let tight = Limits {
        max_header: 4,
        max_zip: 4,
        max_zip_entries: 1,
        ..l()
    };
    // Only four bytes are read: `GIF8` is not a row.
    assert_eq!(sniff(&gif(), None, false, &tight).essence(), "text/plain");
    // `\x89PNG` has no byte that text lacks, and four bytes are all it sees.
    assert_eq!(sniff(&png(), None, false, &tight).essence(), "text/plain");
    assert_eq!(
        sniff(&[0, 1, 2], None, false, &tight).essence(),
        "application/octet-stream"
    );
    // A zip's first four bytes are the row, and then it is left as a zip.
    assert_eq!(
        sniff(
            &odf("application/vnd.oasis.opendocument.text"),
            None,
            false,
            &tight
        )
        .essence(),
        "application/zip"
    );
}
