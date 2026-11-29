use super::*;
use crate::msix::tests::{AT, Space, xhci_like};
use core::cell::Cell;

const BAR4: (u64, u64) = (0xFE00_0000, 0x4000);

fn vendor(space: &Space, at: u16, next: u16, cap_len: u8, cfg_type: u8, place: (u8, u32, u32)) {
    let header = u32::from(CAP_VENDOR)
        | u32::from(next) << 8
        | u32::from(cap_len) << 16
        | u32::from(cfg_type) << 24;
    space.set(at, header);
    space.set(at + 4, place.0.into());
    space.set(at + 8, place.1);
    space.set(at + 12, place.2);
}

/// QEMU's virtio-net: MSI-X at 0x98, then common, ISR, device and notify
/// configuration in BAR 4 a page each, and the PCI configuration access
/// capability last.
fn qemu_net() -> Space {
    let space = Space::default();
    space.set(0x04, STATUS_CAPABILITIES);
    space.set(CAPABILITY_POINTER, 0x98);
    space.set(0x98, 0x11 | 0x84 << 8);
    vendor(&space, 0x84, 0x74, 16, COMMON_CFG, (4, 0, 0x1000));
    vendor(&space, 0x74, 0x64, 16, ISR_CFG, (4, 0x1000, 0x1000));
    vendor(&space, 0x64, 0x50, 16, DEVICE_CFG, (4, 0x2000, 0x1000));
    vendor(&space, 0x50, 0x40, 20, NOTIFY_CFG, (4, 0x3000, 0x1000));
    space.set(0x50 + 16, 4);
    vendor(&space, 0x40, 0, 20, 5, (0, 0, 0));
    space
}

fn bars(index: u8) -> Option<(u64, u64)> {
    (index == 4).then_some(BAR4)
}

fn region(offset: u64, len: u64) -> Region {
    Region {
        phys: BAR4.0 + offset,
        len,
    }
}

#[test]
fn qemus_virtio_net_layout_is_taken() {
    let layout = layout(&qemu_net(), AT(), bars).unwrap();
    assert_eq!(layout.common, region(0, 0x1000));
    assert_eq!(layout.notify, region(0x3000, 0x1000));
    assert_eq!(layout.multiplier, 4);
    assert_eq!(
        layout.regions,
        [
            region(0, 0x1000),
            region(0x3000, 0x1000),
            region(0x1000, 0x1000),
            region(0x2000, 0x1000)
        ]
    );
}

/// H7-1: virtio-drivers' iterator has no hop count, so a list that loops
/// hangs `PciTransport::new`; the walk before it refuses one.
#[test]
fn a_looping_capability_list_is_refused() {
    let space = qemu_net();
    space.set(0x40, space.get(0x40) | 0x40 << 8);
    assert_eq!(layout(&space, AT(), bars), Err(CapError::Loops), "itself");
    space.set(0x40, space.get(0x40) & !0xFF00 | 0x50 << 8);
    assert_eq!(
        layout(&space, AT(), bars),
        Err(CapError::Loops),
        "0x50 again"
    );
    let cycle = Space::default();
    cycle.set(0x04, STATUS_CAPABILITIES);
    cycle.set(CAPABILITY_POINTER, 0x40);
    cycle.set(0x40, 0x09 | 0x50 << 8);
    cycle.set(0x50, 0x09 | 0x40 << 8);
    assert_eq!(layout(&cycle, AT(), bars), Err(CapError::Loops), "two");
    // A list that ends is walked to its end: this one has no virtio in it.
    let xhci = xhci_like();
    assert_eq!(
        layout(&xhci, AT(), bars),
        Err(CapError::Missing(COMMON_CFG))
    );
    // So does one whose next is unaligned or into the header.
    let space = qemu_net();
    space.set(0x40, space.get(0x40) | 0x22 << 8);
    assert!(layout(&space, AT(), bars).is_ok());
}

/// H7-2: virtio-drivers adds a structure's offset and length in u32, so an
/// offset near 4 GiB wraps past its BAR check; and a capability's field
/// offsets in u8.
#[test]
fn a_structure_outside_its_bar_or_a_capability_too_high_is_refused() {
    let space = qemu_net();
    space.set(0x84 + 8, 0xFFFF_FFF0);
    space.set(0x84 + 12, 0x48);
    assert_eq!(
        layout(&space, AT(), bars),
        Err(CapError::OutsideBar(4)),
        "wraps u32 to 0x38"
    );
    space.set(0x84 + 8, 0x3FF0);
    assert_eq!(
        layout(&space, AT(), bars),
        Err(CapError::OutsideBar(4)),
        "runs past the end"
    );
    space.set(0x84 + 8, 0);
    space.set(0x84 + 12, 0x1000);
    // A vendor capability at 0xF8: its length at +12 is past 0xFF.
    space.set(0x40, space.get(0x40) | 0xF8 << 8);
    vendor(&space, 0xF8, 0, 16, 5, (0, 0, 0));
    assert_eq!(layout(&space, AT(), bars), Err(CapError::TooHigh(0xF8)));
    vendor(&space, 0xEC, 0, 20, 5, (0, 0, 0));
    space.set(0x40, space.get(0x40) & !0xFF00 | 0xEC << 8);
    assert!(layout(&space, AT(), bars).is_ok(), "0xEC still fits");
}

#[test]
fn a_structure_in_no_memory_bar_or_too_short_is_refused() {
    let space = qemu_net();
    space.set(0x74 + 4, 6);
    assert_eq!(layout(&space, AT(), bars), Err(CapError::NoBar(6)));
    space.set(0x74 + 4, 5);
    assert_eq!(layout(&space, AT(), bars), Err(CapError::NoBar(5)));
    space.set(0x74 + 4, 4);
    space.set(0x84 + 12, 0x30);
    assert_eq!(
        layout(&space, AT(), bars),
        Err(CapError::Missing(COMMON_CFG))
    );
    space.set(0x84 + 12, 0x1000);
    // A notify capability too short for its multiplier is skipped, as
    // virtio-drivers skips it.
    space.set(0x50, space.get(0x50) & !0xFF_0000 | 16 << 16);
    assert_eq!(
        layout(&space, AT(), bars),
        Err(CapError::Missing(NOTIFY_CFG))
    );
}

/// H7-3: virtio-drivers' notify unwraps the index a device's
/// `queue_notify_off` gives.
#[test]
fn a_notify_offset_outside_the_region_has_no_index() {
    assert_eq!(notify_index(0xFFFF, 4, 0x1000), None);
    for queue in 0..4 {
        assert_eq!(notify_index(queue, 4, 0x1000), Some(4 * u64::from(queue)));
    }
    assert_eq!(notify_index(1023, 4, 0x1000), Some(4092), "the last one");
    assert_eq!(notify_index(1024, 4, 0x1000), None, "one past");
    assert_eq!(notify_index(0xFFFF, 0, 2), Some(0), "every queue at 0");
    assert_eq!(notify_index(0, 0, 0), None, "an empty region");
    assert_eq!(notify_index(1, 3, 0x1000), None, "odd");
}

/// H7-4: virtio-drivers' drop waits for `device_status` to read 0 with no
/// bound, and an all-ones function never does.
#[test]
fn a_reset_that_never_settles_gives_up_within_its_budget() {
    let clock = Cell::new(0u64);
    let polls = Cell::new(0u32);
    let now = || {
        clock.set(clock.get() + 1_000_000);
        clock.get()
    };
    let stuck = || {
        polls.set(polls.get() + 1);
        0xFF
    };
    assert!(!reset_settled(stuck, now, 100_000_000));
    assert!((100..=102).contains(&polls.get()), "{} polls", polls.get());
    let reads = Cell::new(0);
    let clears = || {
        reads.set(reads.get() + 1);
        if reads.get() < 3 { 0x0F } else { 0 }
    };
    assert!(reset_settled(clears, now, 100_000_000));
    assert_eq!(reads.get(), 3);
}

/// virtio-drivers maps each structure whole: a length near 4 GiB in a large
/// BAR would map gigabytes and run the kernel out of page tables.
#[test]
fn a_structure_larger_than_any_device_needs_is_refused() {
    let big = |index: u8| (index == 4).then_some((0x40_0000_0000, 16 << 30));
    let space = qemu_net();
    assert!(layout(&space, AT(), big).is_ok());
    space.set(0x74 + 12, 0xFFFF_F000);
    assert_eq!(layout(&space, AT(), big), Err(CapError::TooLarge(ISR_CFG)));
    space.set(0x74 + 12, 0x1000);
    space.set(0x50 + 12, (MAX_NOTIFY_BYTES + 2) as u32);
    assert_eq!(
        layout(&space, AT(), big),
        Err(CapError::TooLarge(NOTIFY_CFG))
    );
    // QEMU's page per queue for 1024 queues is the most taken.
    space.set(0x50 + 12, MAX_NOTIFY_BYTES as u32);
    assert!(layout(&space, AT(), big).is_ok());
    space.set(0x84 + 12, (MAX_STRUCTURE_BYTES + 1) as u32);
    assert_eq!(
        layout(&space, AT(), big),
        Err(CapError::TooLarge(COMMON_CFG))
    );
}

/// A confined device's drop turns bus mastering off even after a reset
/// that settled: its entry names the virtio domain, where every virtio
/// device's rings are. One not confined keeps it unless the reset failed.
#[test]
fn a_confined_device_always_loses_bus_mastering_on_drop() {
    assert!(clears_bus_master(true, true));
    assert!(clears_bus_master(true, false));
    assert!(clears_bus_master(false, false));
    assert!(!clears_bus_master(false, true));
}

/// Bus Master Enable is cleared with the rest of the command kept, the
/// status half written as zeros, and read back; a function that keeps the
/// bit is reported.
#[test]
fn bus_mastering_off_is_read_back() {
    let register = Cell::new(0xFFFF_0507u32);
    let writes = Cell::new(0);
    let written = Cell::new(0u32);
    let off = bus_master_off(
        || register.get(),
        |value| {
            writes.set(writes.get() + 1);
            written.set(value);
            register.set(register.get() & 0xFFFF_0000 | value);
        },
    );
    assert!(off);
    assert_eq!((writes.get(), written.get()), (1, 0x0503));
    let stuck = bus_master_off(|| 0x0007, |_| {});
    assert!(!stuck, "a bit that reads back set is reported");
}
