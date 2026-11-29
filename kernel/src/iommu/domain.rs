//! `iommu=on`: the virtio domain (ADR 0007 section 5; spike S07-2 showed it
//! under QEMU). One page table, identity-mapped (IOVA = physical address),
//! holds what the kernel handed any virtio device: the bounce slots, the
//! rings and other `dma_alloc` memory, and buffers shared in place while
//! they are shared ([`amdvi::domain`] keeps the holds and the free rule).
//! Every virtio function is confined to it or not driven at all
//! ([`admit`]): one left on pass-through could be steered through rings a
//! confined device can rewrite. Every other device passes through.
//!
//! Each map and unmap is followed by INVALIDATE_IOMMU_PAGES with PDE and a
//! COMPLETION_WAIT, and a table an unmap empties is freed only once that
//! completed; memory the IOMMU may still reach is never freed.
//!
//! Faults are not handled yet: a device's DMA outside the table is blocked
//! and logged in the event log, which only [`events`] reads. Under QEMU one
//! bad write logs many IO_PAGE_FAULTs, and the descriptor still comes back
//! used (the S07-2 decisions row).

use super::{STORE, Unit, release as free, zeroed};
use crate::{log, memory, threads};
use acpitables::ivrs::Ivhd;
use alloc::vec::Vec;
use amdvi::command::{Command, Pages};
use amdvi::domain::{Domain, Flush, HoldError};
use amdvi::dte::{DeviceEntry, ENTRY_BYTES};
use amdvi::event::Event;
use amdvi::pagetable::DmaAlloc;
use core::sync::atomic::{Ordering, fence};
use spin::Mutex;

/// The domain every confined virtio device's entry names (1 is pass-through's).
const VIRTIO_DOMAIN: u16 = 2;
/// A 4-level table covers 48 bits of IOVA, so every physical address.
const LEVELS: u8 = 4;

/// The unit kept for confinement and its one domain.
struct Kept {
    unit: Unit,
    /// The unit's IVHD: which requester IDs it translates, and under which
    /// alias ([`Ivhd::device`]).
    ivhd: Ivhd,
    domain: Domain,
    /// A different store for each completion wait, so a wait never takes
    /// an earlier one's store for its own.
    waits: u64,
}

// SAFETY: the unit's registers and memory are reached only under KEPT's lock.
unsafe impl Send for Kept {}

static KEPT: Mutex<Option<Kept>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Option<Kept>) -> R) -> R {
    // Never preempted holding the lock, as the HAL's pool is. Interrupts
    // stay on: the tables are allocated and freed in here through
    // `memory::with`, and no HAL call runs in an interrupt handler.
    threads::preempt_disable();
    let result = f(&mut KEPT.lock());
    threads::preempt_enable();
    result
}

/// Page-table frames from the kernel's allocator, read and written through
/// the direct map. `amdvi::domain` keeps the tables an unmap retires.
struct Frames;

impl DmaAlloc for Frames {
    fn alloc(&mut self) -> Option<u64> {
        zeroed(1)
    }

    fn retire(&mut self, _phys: u64) {}

    fn read(&self, phys: u64, index: usize) -> u64 {
        // SAFETY: `phys` is a table frame `alloc` gave, in the direct map.
        unsafe {
            core::ptr::read_volatile((memory::hhdm() + phys + 8 * index as u64) as *const u64)
        }
    }

    fn write(&mut self, phys: u64, index: usize, value: u64) {
        // SAFETY: as in `read`.
        unsafe {
            core::ptr::write_volatile(
                (memory::hhdm() + phys + 8 * index as u64) as *mut u64,
                value,
            )
        }
    }
}

/// The unit's flush: INVALIDATE_IOMMU_PAGES over the domain with PDE, then
/// a COMPLETION_WAIT with a store of its own.
struct Waits<'a> {
    unit: &'a mut Unit,
    waits: &'a mut u64,
}

impl Waits<'_> {
    fn wait(&mut self) -> Result<(), &'static str> {
        *self.waits += 1;
        let data = STORE + 0x100 + *self.waits;
        self.unit.wait(data, false).map(|_| ())
    }
}

impl Flush for Waits<'_> {
    fn flush(&mut self) -> bool {
        let staged = self.unit.stage(&Command::InvalidateIommuPages {
            domain: VIRTIO_DOMAIN,
            pages: Pages::All,
            pde: true,
        });
        let done = staged.and_then(|()| self.wait());
        if let Err(why) = done {
            log!("iommu: an invalidation of the virtio domain did not complete: {why}");
        }
        done.is_ok()
    }
}

fn free_tables(tables: Vec<u64>) {
    for table in tables {
        free(table, 1);
    }
}

/// Keeps `unit` for confinement, described by `ivhd`: the virtio domain's
/// empty table is made, and no device names it yet.
pub(super) fn keep(unit: Unit, ivhd: Ivhd) -> Result<(), &'static str> {
    let domain = Domain::new(&mut Frames, LEVELS).map_err(|_| "no memory for a page table")?;
    with(|kept| {
        *kept = Some(Kept {
            unit,
            ivhd,
            domain,
            waits: 0,
        })
    });
    Ok(())
}

/// Whether `iommu=on` kept a unit, so virtio devices are confined.
pub fn on() -> bool {
    with(|kept| kept.is_some())
}

/// Whether a virtio function with requester ID `device` (bus << 8 |
/// device << 3 | function) is driven, and whether to ack ACCESS_PLATFORM
/// (`offered` says if it offers it): [`amdvi::domain::admit`], with the
/// IVHD's entry for it and [`confine`].
pub fn admit(device: u16, offered: bool) -> Result<bool, &'static str> {
    let listed = with(|kept| {
        kept.as_ref().map(|k| {
            k.ivhd
                .device(device)
                .map(|d| d.alias.filter(|&alias| alias != device))
        })
    });
    match listed {
        None => amdvi::domain::admit(false, offered, None, || Ok(())),
        Some(listed) => amdvi::domain::admit(true, offered, listed, || confine(device)),
    }
}

/// Points `device`'s entry at the virtio domain, then INVALIDATE_DEVTAB_ENTRY
/// and a COMPLETION_WAIT. An error leaves the entry pass-through again.
fn confine(device: u16) -> Result<(), &'static str> {
    with(|kept| {
        let kept = kept.as_mut().ok_or("no unit kept for confinement")?;
        let words = DeviceEntry::paged_for(VIRTIO_DOMAIN, kept.domain.table())
            .encode()
            .map_err(|_| "its entry does not encode")?;
        let at = (memory::hhdm() + kept.unit.devices + u64::from(device) * ENTRY_BYTES as u64)
            as *mut u64;
        // SAFETY: entry `device` lies inside the unit's device table.
        let before: [u64; 4] = core::array::from_fn(|i| unsafe { at.add(i).read_volatile() });
        // The low word (V, TV, Mode, root) last, so the entry never names
        // the new table with the old domain.
        for index in [3, 2, 1, 0] {
            // SAFETY: as above.
            unsafe { at.add(index).write_volatile(words[index]) };
        }
        fence(Ordering::SeqCst);
        let mut waits = Waits {
            unit: &mut kept.unit,
            waits: &mut kept.waits,
        };
        let done = waits
            .unit
            .stage(&Command::InvalidateDevtabEntry { device })
            .and_then(|()| waits.wait());
        if let Err(why) = done {
            // Back to pass-through, the low word first, so the entry never
            // names the virtio table with the old domain.
            for index in [0, 1, 2, 3] {
                // SAFETY: as above.
                unsafe { at.add(index).write_volatile(before[index]) };
            }
            fence(Ordering::SeqCst);
            return Err(why);
        }
        Ok(())
    })
}

/// Why a hold mapped nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unheld {
    /// Nothing was mapped: the caller may free its memory.
    Unmapped,
    /// The flush after the undo did not complete: the caller keeps its memory.
    Kept,
}

/// Holds the pages under `bytes` bytes from `phys` in the virtio domain,
/// mapping those not held yet. Nothing when `iommu=on` kept no unit.
pub fn hold(phys: u64, bytes: u64) -> Result<(), Unheld> {
    with(|kept| {
        let Some(kept) = kept.as_mut() else {
            return Ok(());
        };
        let mut waits = Waits {
            unit: &mut kept.unit,
            waits: &mut kept.waits,
        };
        match kept.domain.hold(&mut Frames, &mut waits, phys, bytes) {
            Ok(held) => {
                // Mapped whatever the wait said: an IOMMU that kept a
                // not-present copy may fault the device's first access.
                if !held.flushed {
                    log!("iommu: the invalidation after a map did not complete");
                }
                free_tables(held.free);
                Ok(())
            }
            Err(HoldError::NoMemory { free }) => {
                free_tables(free);
                Err(Unheld::Unmapped)
            }
            Err(HoldError::Stuck) => Err(Unheld::Kept),
        }
    })
}

/// Releases one hold on those pages, unmapping the pages no hold keeps.
/// An error means the IOMMU may still reach them: the caller must not free
/// the memory.
pub fn release(phys: u64, bytes: u64) -> Result<(), &'static str> {
    with(|kept| {
        let Some(kept) = kept.as_mut() else {
            return Ok(());
        };
        let mut waits = Waits {
            unit: &mut kept.unit,
            waits: &mut kept.waits,
        };
        let tables = kept
            .domain
            .release(&mut Frames, &mut waits, phys, bytes)
            .map_err(|_| "the invalidation after an unmap did not complete")?;
        free_tables(tables);
        Ok(())
    })
}

/// The events the kept unit logged since the last call; none without it.
pub fn events() -> Result<Vec<Event>, &'static str> {
    with(|kept| match kept.as_ref() {
        Some(kept) => kept.unit.events(),
        None => Ok(Vec::new()),
    })
}
