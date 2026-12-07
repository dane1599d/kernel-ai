//! Work follows the ceilings: a counting allocator totals every byte the
//! running thread asks for (per thread, so the harness's output thread cannot
//! add to a test's total).

mod common;
use common::*;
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

const MIB: usize = 1 << 20;

#[test]
fn a_flac_picture_is_a_range_and_costs_nothing_to_read() {
    let img = png(16 * MIB - 1000);
    let file = flac(&[streaminfo(), (6, pic(3, "image/png", &img).block())]);
    let start = Instant::now();
    let (c, asked) = counted(|| read_flac(&file, &l()).unwrap());
    assert_eq!(c.pictures[0].len(), img.len());
    assert!(asked < 2048, "{asked}");
    assert!(start.elapsed().as_secs() < 5);
    // A big thing that is not an image, and a link with a long tail: only the
    // header of either is looked at.
    for (mime, data) in [
        ("image/png", vec![b'a'; 16 * MIB - 1000]),
        ("-->", vec![b'u'; 8 * MIB]),
    ] {
        let file = flac(&[(6, pic(3, mime, &data).block())]);
        let (c, asked) = counted(|| read_flac(&file, &l()).unwrap());
        assert_eq!(c.refused.len(), 1);
        assert!(asked < 1024, "{asked}");
    }
    // A description of a megabyte of what is taken out keeps nothing.
    let junk = "\u{202e}\0".repeat(MIB / 2);
    let img = png(100);
    let p = Pic {
        desc: junk.as_bytes(),
        ..pic(3, "image/png", &img)
    };
    let file = flac(&[(6, p.block())]);
    let (c, asked) = counted(|| read_flac(&file, &l()).unwrap());
    assert_eq!(c.pictures[0].description, "");
    assert!(asked < 2048, "{asked}");
    // And one of a megabyte of text keeps `max_text` bytes.
    let text = "ab".repeat(MIB / 2);
    let p = Pic {
        desc: text.as_bytes(),
        ..pic(3, "image/png", &img)
    };
    let file = flac(&[(6, p.block())]);
    let (c, asked) = counted(|| read_flac(&file, &l()).unwrap());
    assert_eq!(c.pictures[0].description.len(), 1024);
    assert!(asked < 8192, "{asked}");
}

#[test]
fn a_flac_of_many_pictures_stops_at_the_ceiling() {
    let blocks: Vec<_> = (0..3000)
        .map(|_| (6u8, pic(3, "image/png", &png(100)).block()))
        .collect();
    let file = flac(&blocks);
    let (c, asked) = counted(|| read_flac(&file, &l()).unwrap());
    assert_eq!((c.pictures.len(), c.dropped), (32, 2968));
    assert!(asked < 64 << 10, "{asked}");
}

#[test]
fn an_ogg_picture_costs_its_packet_and_its_bytes() {
    let img = png(4 * MIB);
    let file = opus_file(&[mbp(&pic(3, "image/png", &img).block())], 255);
    let start = Instant::now();
    let (c, asked) = counted(|| read_ogg(&file, &l()).unwrap());
    assert_eq!(c.pictures[0].len(), img.len());
    // The packet (at most twice over while it grows) and the decoded block.
    assert!(asked < 4 * img.len() + (64 << 10), "{asked}");
    assert!(start.elapsed().as_secs() < 10);
}

#[test]
fn base64_that_is_wrong_is_found_before_it_is_decoded() {
    let n = 8 * MIB;
    let bad = [
        b"METADATA_BLOCK_PICTURE=".to_vec(),
        vec![b'A'; n - 1],
        b"!".to_vec(),
    ]
    .concat();
    let file = vorbis_file(&[bad], 255);
    let (c, asked) = counted(|| read_ogg(&file, &l()).unwrap());
    assert_eq!(c.refused[0].why, Refusal::Base64);
    // The packet, and nothing for the bytes.
    assert!(asked < 2 * n + (64 << 10), "{asked}");
    // A value past the cap is not even looked at.
    let tight = Limits {
        max_base64: 1000,
        ..l()
    };
    let (c, asked2) = counted(|| read_ogg(&file, &tight).unwrap());
    assert_eq!(c.refused[0].why, Refusal::TooBig);
    assert!(asked2 < 2 * n + (64 << 10), "{asked2}");
}

#[test]
fn a_packet_over_its_ceiling_is_not_gathered() {
    let file = vorbis_file(&[[b"X=".to_vec(), vec![b'a'; 40 * MIB]].concat()], 255);
    let tight = Limits {
        max_block: MIB,
        ..l()
    };
    let (r, asked) = counted(|| read_ogg(&file, &tight));
    assert_eq!(r, Err(Error::TooBig(Ceiling::Block)));
    assert!(asked < 2 * MIB + (64 << 10), "{asked}");
}

#[test]
fn a_flood_of_pages_stops_at_the_ceiling() {
    // The id packet is page 0; the stream goes on and never finishes its
    // comment header.
    let mut f = ogg(9, &[opus_id()], 255);
    let mut seq = 1;
    f.extend(page(0, 9, seq, &[255], &[0; 255]));
    for _ in 0..100_000 {
        seq += 1;
        f.extend(page(1, 9, seq, &[255], &[0; 255]));
    }
    let start = Instant::now();
    let (r, asked) = counted(|| read_ogg(&f, &l()));
    assert!(matches!(r, Err(Error::TooBig(Ceiling::Pages))), "{r:?}");
    assert!(asked < 2 * 1024 * 255 + 4096, "{asked}");
    assert!(start.elapsed().as_secs() < 5);
}

#[test]
fn a_thumbnail_costs_nothing_to_read() {
    let thumb = jpeg(40_000);
    let mut file = photo(&thumb);
    // A big image after the Exif.
    file.extend(vec![0u8; 20 * MIB]);
    let (c, asked) = counted(|| read_exif(&file, &l()).unwrap());
    assert_eq!(c.pictures[0].len(), thumb.len());
    assert!(asked < 4096, "{asked}");
    let (_, asked) = counted(|| read(&file, &l()).unwrap());
    assert!(asked < 4096, "{asked}");
}
