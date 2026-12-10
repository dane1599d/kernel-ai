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
fn a_claimed_pax_size_is_refused_before_it_is_allocated() {
    let open = Limits {
        max_entry: u64::MAX,
        max_total: u64::MAX,
        ..Limits::default()
    };
    // 1 TiB, and the most u64 holds, behind a header that says 0: too large,
    // or with no limits cut short.
    for (size, limits) in [
        ("1099511627776", Limits::default()),
        ("1099511627776", open),
        ("18446744073709551615", open),
    ] {
        let bytes = tar(&[pax(b'x', &[("size", size)]), file("f", b"")]);
        let (r, peak) = hostile::peak_alloc(|| Archive::open(&bytes, limits).is_err());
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
    // 9,950 files and the 50 folders they imply: the cap.
    let n = 9_950;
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

#[test]
fn deep_names_cannot_imply_more_folders_than_the_cap() {
    // Each file 31 folders deep, none shared: 32 steps a file.
    let deep = |i: usize| {
        let dirs: Vec<String> = (0..31).map(|d| format!("d{i}x{d}")).collect();
        [
            gnu_long(b'L', &format!("{}/f", dirs.join("/"))),
            gnu_file("f", b""),
        ]
        .concat()
    };
    let fits: Vec<_> = (0..300).map(deep).collect();
    let bytes = gzip(&tar(&fits));
    let archive = Archive::open(&bytes, Limits::default()).unwrap();
    let (plan, peak) = hostile::peak_alloc(|| archive.plan());
    assert_eq!(plan.len(), 300 * 32);
    assert!(
        peak < 2000 * plan.len(),
        "{peak} bytes for {} steps",
        plan.len()
    );
    let (r, peak) = hostile::peak_alloc(|| {
        let mut tree = kaitar::Tree::default();
        archive.extract(&mut tree).map(|_| tree.folders.len())
    });
    assert_eq!(r, Ok(300 * 31));
    assert!(peak < FIXED + 2000 * plan.len(), "{peak} bytes extracting");
    // 400 such files would be 12,800 steps: refused, before the plan exists.
    let over: Vec<_> = (0..400).map(deep).collect();
    let bytes = gzip(&tar(&over));
    let (r, peak) = hostile::peak_alloc(|| Archive::open(&bytes, Limits::default()).err());
    assert!(matches!(r, Some(Error::TooManyEntries { .. })));
    assert!(peak < FIXED + 2000 * 10_000, "{peak} bytes");
}
