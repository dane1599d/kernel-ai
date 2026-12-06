//! The share count: a page two buffers share is unmapped only after both.

use amdvi::refs::{PageRefs, pages};

#[test]
fn a_page_two_shares_hold_is_unmapped_after_the_second() {
    let mut refs = PageRefs::new();
    assert_eq!(refs.hold(0x1000, 64), [0x1000]);
    // A second buffer in the same page maps nothing more.
    assert_eq!(refs.hold(0x1800, 64), [] as [u64; 0]);
    assert_eq!(refs.release(0x1000, 64), [] as [u64; 0]);
    assert!(refs.holds(0x1fff));
    assert_eq!(refs.release(0x1800, 64), [0x1000]);
    assert!(!refs.holds(0x1000));
}

#[test]
fn a_buffer_across_pages_holds_each_and_only_new_ones_map() {
    let mut refs = PageRefs::new();
    assert_eq!(refs.hold(0x2000, 4096), [0x2000]);
    // 0x2ff0..0x4010 touches three pages; 0x2000 is held already.
    assert_eq!(refs.hold(0x2ff0, 0x1020), [0x3000, 0x4000]);
    assert_eq!(refs.release(0x2ff0, 0x1020), [0x3000, 0x4000]);
    assert_eq!(refs.release(0x2000, 4096), [0x2000]);
}

#[test]
fn a_release_of_what_is_not_held_changes_nothing() {
    let mut refs = PageRefs::new();
    assert_eq!(refs.release(0x5000, 8), [] as [u64; 0]);
    assert_eq!(refs.hold(0x5000, 8), [0x5000]);
    assert_eq!(refs.release(0x6000, 8), [] as [u64; 0]);
    assert!(refs.holds(0x5000));
}

#[test]
fn zero_bytes_is_one_page_and_an_exact_end_stops_there() {
    assert_eq!(pages(0x7000, 0).collect::<Vec<_>>(), [0x7000]);
    assert_eq!(pages(0x7000, 4096).collect::<Vec<_>>(), [0x7000]);
    assert_eq!(pages(0x7000, 4097).collect::<Vec<_>>(), [0x7000, 0x8000]);
}
