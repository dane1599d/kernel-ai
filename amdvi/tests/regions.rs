//! The lock-free table of regions the virtio domain holds for good: a share
//! inside one needs no hold, and nothing outside one is taken for it.

use amdvi::regions::{Region, Regions};

#[test]
fn a_buffer_inside_a_noted_region_is_covered_and_nothing_else() {
    let held: Regions<4> = Regions::new();
    let page = Region::new(0x20_0000, 1).unwrap();
    assert!(!held.covers(0x20_0000, 64));
    assert!(held.add(page));
    assert!(held.covers(0x20_0000, 64));
    assert!(held.covers(0x20_0f00, 0x100));
    assert!(held.covers(0x20_0000, 0), "a zero-length share is one byte");
    // One byte past the page, before it, or straddling its end: not covered.
    assert!(!held.covers(0x20_1000, 1));
    assert!(!held.covers(0x1f_ffff, 2));
    assert!(!held.covers(0x20_0f00, 0x101));
    assert!(!held.covers(u64::MAX, 2));
}

#[test]
fn a_removed_region_covers_nothing_and_its_entry_is_reused() {
    let held: Regions<1> = Regions::new();
    let a = Region::new(0x10_0000, 2).unwrap();
    let b = Region::new(0x30_0000, 1).unwrap();
    assert!(held.add(a));
    assert!(!held.add(b), "the table is full: b's shares take holds");
    assert!(!held.covers(0x30_0000, 1));
    assert!(held.remove(a));
    assert!(!held.remove(a));
    assert!(!held.covers(0x10_1000, 16));
    assert!(held.add(b));
    assert!(held.covers(0x30_0000, 1));
}

#[test]
fn a_region_is_whole_pages_and_never_frame_zero() {
    assert!(Region::new(0, 1).is_none());
    assert!(Region::new(0x1000, 0).is_none());
    assert!(Region::new(0x1001, 1).is_none());
    assert!(Region::new(1 << 52, 1).is_none());
    assert!(Region::new(0x1000, Region::MAX_PAGES + 1).is_none());
    assert!(Region::new(0x1000, Region::MAX_PAGES).is_some());
}
