//! The virtio domain's rules, over a fake allocator and a flush that can be
//! told to fail: a table an unmap empties is freed only after a completed
//! flush, and every virtio function is confined or refused.

mod kit;

use amdvi::domain::{Domain, Flush, Held, HoldError, Stuck, admit, tables_for};
use amdvi::pagetable::DmaAlloc;
use kit::FakeDma;

/// A flush that completes while `ok`, counting each.
struct Sink {
    ok: bool,
    flushes: usize,
}

impl Flush for Sink {
    fn flush(&mut self) -> bool {
        self.flushes += 1;
        self.ok
    }
}

fn sink(ok: bool) -> Sink {
    Sink { ok, flushes: 0 }
}

#[test]
fn a_hold_maps_and_flushes_once_and_a_second_hold_of_the_page_does_neither() {
    let mut a = FakeDma::new();
    let mut f = sink(true);
    let mut d = Domain::new(&mut a, 4).unwrap();
    let held = d.hold(&mut a, &mut f, 0x20_0000, 64).unwrap();
    assert_eq!(
        held,
        Held {
            free: vec![],
            flushed: true
        }
    );
    assert!(d.mapped(&a, 0x20_0000));
    assert_eq!(f.flushes, 1);
    d.hold(&mut a, &mut f, 0x20_0800, 64).unwrap();
    assert_eq!(f.flushes, 1);
}

#[test]
fn emptied_tables_are_freed_only_after_a_completed_flush() {
    let mut a = FakeDma::new();
    let mut f = sink(true);
    let mut d = Domain::new(&mut a, 4).unwrap();
    d.hold(&mut a, &mut f, 0x4000_0000, 4096).unwrap();
    // The flush after the unmap fails: the tables it emptied are kept.
    f.ok = false;
    assert_eq!(
        d.release(&mut a, &mut f, 0x4000_0000, 4096),
        Err(Stuck::NotFlushed)
    );
    assert!(!d.mapped(&a, 0x4000_0000));
    let kept = d.retired();
    assert!(kept > 0);
    // A later hold whose flush fails frees nothing either.
    let held = d.hold(&mut a, &mut f, 0x8000_0000, 4096).unwrap();
    assert_eq!(
        held,
        Held {
            free: vec![],
            flushed: false
        }
    );
    assert_eq!(d.retired(), kept);
    // The next completed flush hands every one of them back.
    f.ok = true;
    let free = d.release(&mut a, &mut f, 0x8000_0000, 4096).unwrap();
    assert!(free.len() > kept);
    assert_eq!(d.retired(), 0);
}

#[test]
fn a_hold_out_of_frames_undoes_flushes_and_frees_only_if_the_flush_completed() {
    for ok in [true, false] {
        let mut a = FakeDma::new();
        let mut f = sink(true);
        let mut d = Domain::new(&mut a, 4).unwrap();
        // Room for two of the three tables a far page needs.
        a.left = 2;
        f.ok = ok;
        let err = d.hold(&mut a, &mut f, 0x7f_0000_0000, 4096).unwrap_err();
        assert_eq!(f.flushes, 1, "the undo is flushed");
        assert!(!d.mapped(&a, 0x7f_0000_0000));
        match err {
            HoldError::NoMemory { free } => {
                assert!(ok);
                assert_eq!(free.len(), 2, "both tables the undo emptied");
            }
            HoldError::Stuck => {
                assert!(!ok);
                assert_eq!(d.retired(), 2, "kept until a flush completes");
            }
        }
    }
}

#[test]
fn a_release_of_a_page_still_held_unmaps_and_flushes_nothing() {
    let mut a = FakeDma::new();
    let mut f = sink(true);
    let mut d = Domain::new(&mut a, 4).unwrap();
    d.hold(&mut a, &mut f, 0x30_0000, 8).unwrap();
    d.hold(&mut a, &mut f, 0x30_0100, 8).unwrap();
    assert_eq!(d.release(&mut a, &mut f, 0x30_0000, 8), Ok(vec![]));
    assert!(d.mapped(&a, 0x30_0000));
    assert_eq!(f.flushes, 1);
}

#[test]
fn without_iommu_on_nothing_is_acked_and_the_device_is_driven() {
    let never = || -> Result<(), &'static str> { panic!("confined without iommu=on") };
    assert_eq!(admit(false, false, true, Some(None), never), Ok(false));
    assert_eq!(admit(false, false, false, None, never), Ok(false));
}

#[test]
fn under_iommu_on_a_device_is_confined_and_acked_or_not_driven() {
    let never = || -> Result<(), &'static str> { panic!("confined when it must be refused") };
    assert_eq!(admit(true, true, true, Some(None), || Ok(())), Ok(true));
    // A failed confine refuses it, so it is never driven on pass-through.
    assert_eq!(
        admit(true, true, true, Some(None), || Err("wait")),
        Err("wait")
    );
    // No ACCESS_PLATFORM: it would bypass the IOMMU.
    assert!(admit(true, true, false, Some(None), never).is_err());
    // Not listed by the IVHD, or listed under an alias: its entry is not its own.
    assert!(admit(true, true, true, None, never).is_err());
    assert!(admit(true, true, true, Some(Some(0x28)), never).is_err());
}

/// iommu=on with no unit kept (no IVRS, or every unit failed) fails closed:
/// the device is refused, not driven on pass-through.
#[test]
fn under_iommu_on_with_no_unit_kept_every_device_is_refused() {
    let never = || -> Result<(), &'static str> { panic!("confined with no unit") };
    assert!(admit(true, false, true, Some(None), never).is_err());
    assert!(admit(true, false, true, None, never).is_err());
}

/// A page whose path this crate did not write (a corrupt PTE) does not
/// unmap: the release says so, so the caller keeps the memory, and the
/// tables the completed flush freed are still handed back.
#[test]
fn a_release_whose_unmap_fails_keeps_the_memory() {
    let mut a = FakeDma::new();
    let mut f = sink(true);
    let mut d = Domain::new(&mut a, 4).unwrap();
    d.hold(&mut a, &mut f, 0x20_0000, 4096).unwrap();
    // 0x20_0000: index 0 at levels 4 and 3, 1 at level 2, 0 at level 1.
    let mut table = d.table().root();
    for at in [0, 0, 1] {
        table = a.read(table, at) & 0x000f_ffff_ffff_f000;
    }
    // A leaf with a Next Level is not one this crate wrote.
    let leaf = a.read(table, 0);
    a.write(table, 0, leaf | 1 << 9);
    assert_eq!(
        d.release(&mut a, &mut f, 0x20_0000, 4096),
        Err(Stuck::NotUnmapped { free: vec![] })
    );
    assert_eq!(f.flushes, 2, "the flush still ran");
}

/// The frames taken before the lock cover any hold: one table per 2 MiB,
/// 1 GiB and 512 GiB region the range touches.
#[test]
fn a_hold_needs_at_most_one_table_per_region_it_touches() {
    assert_eq!(tables_for(0x20_0000, 0, 4), 0);
    assert_eq!(tables_for(0x20_0000, 4096, 4), 3);
    // 512 KiB inside one 2 MiB region, and across a 2 MiB line.
    assert_eq!(tables_for(0x20_0000, 512 * 1024, 4), 3);
    assert_eq!(tables_for(0x3f_f000, 8192, 4), 4);
    // Across a 1 GiB line: two of each of the lower two levels.
    assert_eq!(tables_for(0x3fff_f000, 8192, 4), 5);
    // Each count is enough: a fresh domain given exactly that many maps it.
    for (phys, bytes) in [
        (0x3f_f000, 8192),
        (0x3fff_f000, 8192),
        (0x7f_0000_0000, 4096),
    ] {
        let mut a = FakeDma::new();
        let mut d = Domain::new(&mut a, 4).unwrap();
        a.left = tables_for(phys, bytes, 4);
        d.hold(&mut a, &mut sink(true), phys, bytes).unwrap();
    }
}
