//! The virtio domain's rules, over a fake allocator and a flush that can be
//! told to fail: a table an unmap empties is freed only after a completed
//! flush, and every virtio function is confined or refused.

mod kit;

use amdvi::domain::{Domain, Flush, Held, HoldError, Stuck, admit};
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
    assert_eq!(d.release(&mut a, &mut f, 0x4000_0000, 4096), Err(Stuck));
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
    assert_eq!(admit(false, true, Some(None), never), Ok(false));
    assert_eq!(admit(false, false, None, never), Ok(false));
}

#[test]
fn under_iommu_on_a_device_is_confined_and_acked_or_not_driven() {
    let never = || -> Result<(), &'static str> { panic!("confined when it must be refused") };
    assert_eq!(admit(true, true, Some(None), || Ok(())), Ok(true));
    // A failed confine refuses it, so it is never driven on pass-through.
    assert_eq!(admit(true, true, Some(None), || Err("wait")), Err("wait"));
    // No ACCESS_PLATFORM: it would bypass the IOMMU.
    assert!(admit(true, false, Some(None), never).is_err());
    // Not listed by the IVHD, or listed under an alias: its entry is not its own.
    assert!(admit(true, true, None, never).is_err());
    assert!(admit(true, true, Some(Some(0x28)), never).is_err());
}
