//! A FLAC whose comment block declares about 10 MiB and 2.6 million comments,
//! in a file of 54 bytes, must be refused without claxon reserving for them
//! (it would reserve about 84 MB before failing). A counting allocator measures
//! the most memory held at once during the decode. This binary holds this one
//! test, so nothing else allocates beside it.

mod common;

use common::*;
use kaiaudio::{Error, Limits, decode};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

struct Counting;

static HELD: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let now = HELD.fetch_add(l.size(), Relaxed) + l.size();
        PEAK.fetch_max(now, Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        HELD.fetch_sub(l.size(), Relaxed);
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static A: Counting = Counting;

#[test]
fn a_lying_comment_block_reserves_nothing() {
    let mut f = Flac::new(44_100, 16, 1);
    f.declared = 100;
    let flac = f.encode(&signal(100, 1, 16));
    // "fLaC", STREAMINFO (not last), then VORBIS_COMMENT, last, of 0x9F0000
    // bytes of which 8 are there: a vendor length of 0 and 2.6 M comments.
    let mut bytes = flac[..4].to_vec();
    bytes.extend_from_slice(&[0, 0, 0, 34]);
    bytes.extend_from_slice(&flac[8..42]);
    bytes.extend_from_slice(&[0x80 | 4, 0x9F, 0, 0]);
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&2_600_000u32.to_le_bytes());
    assert_eq!(bytes.len(), 54);
    let held = HELD.load(Relaxed);
    PEAK.store(held, Relaxed);
    let r = decode(&bytes, &Limits::default());
    let peak = PEAK.load(Relaxed) - held;
    assert_eq!(r.unwrap_err(), Error::Truncated);
    assert!(peak < 1 << 20, "the decode held {peak} bytes at once");
}
