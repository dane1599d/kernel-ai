//! Memory bounds, counted per thread by testkit's allocator: what an archive
//! costs to open is a fixed amount for the gzip window and buffers, plus its
//! entry list; never the size its headers claim or what it inflates to.

#[path = "../../testkit/hostile.rs"]
mod hostile;
mod kit;

use kaitar::{Archive, Error, Limits};
use kit::*;

/// The inflate state and its output buffer, and a little.
const FIXED: usize = 256 << 10;

#[test]
fn a_gzip_bomb_costs_a_fixed_amount() {
    let bomb = gzip(&tar(&[file("zeros", &vec![0; 64 << 20])]));
    let (r, peak) = hostile::peak_alloc(|| Archive::open(&bomb, Limits::default()).err());
    assert_eq!(r, Some(Error::Ratio));
    assert!(peak < FIXED, "{peak} bytes");
}

#[test]
fn a_large_file_is_never_held_while_opening() {
    let noise: Vec<u8> = (0..4u32 << 20)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();
    for bytes in [
        tar(&[file("big", &[9; 8 << 20])]),
        gzip(&tar(&[file("big", &noise)])),
    ] {
        let (r, peak) = hostile::peak_alloc(|| {
            Archive::open(&bytes, Limits::default()).map(|a| a.entries().len())
        });
        assert_eq!(r, Ok(1));
        assert!(peak < FIXED, "{peak} bytes");
    }
}

#[test]
fn claimed_sizes_are_refused_before_they_are_allocated() {
    let mut h = header(b"PaxHeaders/x", b'x', 0, false);
    set(&mut h, 124, b"07777777777\0");
    let pax = tar(&[h.to_vec(), file("f", b"")]);
    let mut h = header(b"././@LongLink", b'L', 0, true);
    set(&mut h, 124, b"07777777777\0");
    let long = tar(&[h.to_vec(), file("f", b"")]);
    let mut h = header(b"f", b'0', 0, false);
    set(&mut h, 124, b"77777777777\0");
    let file_size = tar(&[h.to_vec()]);
    for bytes in [pax, long, file_size] {
        let (r, peak) = hostile::peak_alloc(|| Archive::open(&bytes, Limits::default()).is_err());
        assert!(r);
        assert!(peak < 4096, "{peak} bytes");
    }
}

#[test]
fn long_names_and_pax_headers_that_are_really_long_are_never_held() {
    let name = "n".repeat(1 << 20);
    let long = tar(&[gnu_long(b'L', &name), gnu_file("f", b"")]);
    let paxed = tar(&[pax(b'x', &[("comment", &name)]), file("f", b"")]);
    for bytes in [long, paxed] {
        let (r, peak) = hostile::peak_alloc(|| Archive::open(&bytes, Limits::default()).is_err());
        assert!(r);
        assert!(peak < 4096, "{peak} bytes");
    }
}

#[test]
fn many_entries_cost_in_proportion_to_their_count() {
    let n = 10_000;
    let parts: Vec<_> = (0..n)
        .map(|i| file(&format!("dir{}/file{i}", i % 50), b"x"))
        .collect();
    let bytes = tar(&parts);
    let (r, peak) =
        hostile::peak_alloc(|| Archive::open(&bytes, Limits::default()).map(|a| a.entries().len()));
    assert_eq!(r, Ok(n));
    // An entry in the list and its name in the duplicate check: about 200
    // bytes each, with their names.
    assert!(peak < FIXED + 300 * n, "{peak} bytes for {n} entries");
}
