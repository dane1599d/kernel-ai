//! `iommu=on`: the virtio domain (ADR 0007 section 5; spike S07-2 showed it
//! under QEMU). One page table, identity-mapped (IOVA = physical address),
//! holds only what the kernel handed a virtio device: the bounce slots, the
//! rings and other `dma_alloc` memory, and buffers shared in place while
//! they are shared. Each device that offers VIRTIO_F_ACCESS_PLATFORM gets a
//! paged device table entry naming it; every other device keeps passing
//! through.
//!
//! A page is mapped on its first hold and unmapped on its last release
//! ([`amdvi::refs`]), with INVALIDATE_IOMMU_PAGES and a COMPLETION_WAIT
//! after either, so the IOMMU caches nothing stale: an IOMMU may cache a
//! page that was not present, and a freed page must not stay reachable.
//! Tables an unmap empties are freed only after that wait.
//!
//! Faults are not handled yet: a device's DMA outside the table is blocked
//! and logged in the event log, which nothing reads after the bring-up.
//! Under QEMU one bad write logs many IO_PAGE_FAULTs, and the descriptor
//! still comes back used (the S07-2 decisions row).

use super::{STORE, Unit, release as free, zeroed};
use crate::log;
use crate::memory;
use alloc::vec::Vec;
use amdvi::command::{Command, Pages};
use amdvi::dte::{DeviceEntry, ENTRY_BYTES};
use amdvi::pagetable::{Access, DmaAlloc, IoPageTable};
use amdvi::refs::PageRefs;
use core::sync::atomic::{Ordering, fence};
use spin::Mutex;
use x86_64::instructions::interrupts::without_interrupts;

/// The domain every confined virtio device's entry names (1 is pass-through's).
const VIRTIO_DOMAIN: u16 = 2;
/// A 4-level table covers 48 bits of IOVA, so every physical address.
const LEVELS: u8 = 4;

/// The unit kept for confinement and its one domain.
struct Domain {
    unit: Unit,
    /// The IVHD's device ranges: the requester IDs this unit translates.
    covers: Vec<(u16, u16)>,
    table: IoPageTable,
    refs: PageRefs,
    frames: Frames,
    /// A different store for each completion wait, so a wait never takes
    /// an earlier one's store for its own.
    waits: u64,
}

// SAFETY: the unit's registers and memory are reached only under DOMAIN's lock.
unsafe impl Send for Domain {}

static DOMAIN: Mutex<Option<Domain>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Option<Domain>) -> R) -> R {
    // The HAL shares from threads that an interrupt may preempt: the lock
    // is never held across one.
    without_interrupts(|| f(&mut DOMAIN.lock()))
}

/// Page-table frames from the kernel's allocator, read and written through
/// the direct map. A table an unmap emptied waits in `retired` until an
/// invalidation with PDE and its wait are done.
#[derive(Default)]
struct Frames {
    retired: Vec<u64>,
}

impl DmaAlloc for Frames {
    fn alloc(&mut self) -> Option<u64> {
        zeroed(1)
    }

    fn retire(&mut self, phys: u64) {
        self.retired.push(phys);
    }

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

impl Domain {
    /// INVALIDATE_IOMMU_PAGES over the whole domain (with its page
    /// directory entries when `pde`), then a COMPLETION_WAIT.
    fn invalidate(&mut self, pde: bool) -> Result<(), &'static str> {
        self.unit.stage(&Command::InvalidateIommuPages {
            domain: VIRTIO_DOMAIN,
            pages: Pages::All,
            pde,
        })?;
        self.waits += 1;
        self.unit
            .wait(STORE + 0x100 + self.waits, false)
            .map(|_| ())
    }
}

/// Keeps `unit` for confinement, its IVHD covering `covers`: the virtio
/// domain's empty table is made, and no device names it yet.
pub(super) fn keep(unit: Unit, covers: Vec<(u16, u16)>) -> Result<(), &'static str> {
    let mut frames = Frames::default();
    let table = IoPageTable::new(&mut frames, LEVELS).map_err(|_| "no memory for a page table")?;
    with(|domain| {
        *domain = Some(Domain {
            unit,
            covers,
            table,
            refs: PageRefs::new(),
            frames,
            waits: 0,
        })
    });
    Ok(())
}

/// Whether `iommu=on` kept a unit, so virtio devices are confined.
pub fn on() -> bool {
    with(|domain| domain.is_some())
}

/// Confines `device` (bus << 8 | device << 3 | function) to the virtio
/// domain: its entry gets the domain's table, then INVALIDATE_DEVTAB_ENTRY
/// and a COMPLETION_WAIT. An error leaves the entry as it was, or
/// pass-through again if the wait failed.
pub fn confine(device: u16) -> Result<(), &'static str> {
    with(|domain| {
        let domain = domain.as_mut().ok_or("no unit kept for confinement")?;
        if !domain
            .covers
            .iter()
            .any(|&(first, last)| (first..=last).contains(&device))
        {
            return Err("the kept IOMMU's IVHD does not list it");
        }
        let words = DeviceEntry::paged_for(VIRTIO_DOMAIN, &domain.table)
            .encode()
            .map_err(|_| "its entry does not encode")?;
        let at = (memory::hhdm() + domain.unit.devices + u64::from(device) * ENTRY_BYTES as u64)
            as *mut u64;
        // SAFETY: entry `device` lies inside the unit's device table.
        let before: [u64; 4] = core::array::from_fn(|i| unsafe { at.add(i).read_volatile() });
        let write = |words: &[u64; 4]| {
            // The low word (V, TV, Mode, root) last, so the entry never names
            // the new table with the old domain.
            for index in [3, 2, 1, 0] {
                // SAFETY: as above.
                unsafe { at.add(index).write_volatile(words[index]) };
            }
            fence(Ordering::SeqCst);
        };
        write(&words);
        domain.waits += 1;
        let data = STORE + 0x100 + domain.waits;
        let done = domain
            .unit
            .stage(&Command::InvalidateDevtabEntry { device })
            .and_then(|()| domain.unit.wait(data, false));
        if let Err(why) = done {
            write(&before);
            return Err(why);
        }
        Ok(())
    })
}

/// Holds the pages under `bytes` bytes from `phys` in the virtio domain,
/// mapping those not held yet. Nothing when `iommu=on` kept no unit. An
/// error maps nothing.
pub fn hold(phys: u64, bytes: u64) -> Result<(), &'static str> {
    with(|domain| {
        let Some(domain) = domain.as_mut() else {
            return Ok(());
        };
        let new = domain.refs.hold(phys, bytes);
        for (n, &page) in new.iter().enumerate() {
            if domain
                .table
                .map(&mut domain.frames, page, page, 1, Access::READ_WRITE)
                .is_err()
            {
                for &done in &new[..n] {
                    let _ = domain.table.unmap(&mut domain.frames, done, 1);
                }
                domain.refs.release(phys, bytes);
                // Tables the undo emptied were never reachable through a
                // cached entry: nothing named these pages before.
                for table in core::mem::take(&mut domain.frames.retired) {
                    free(table, 1);
                }
                return Err("no memory for the virtio domain's page table");
            }
        }
        // The pages are mapped and held whatever the wait says: an IOMMU that
        // kept a not-present copy may fault the device's first access, which
        // the event log records; nothing it can reach is unmapped.
        if !new.is_empty()
            && let Err(why) = domain.invalidate(false)
        {
            log!("iommu: the invalidation after a map did not complete: {why}");
        }
        Ok(())
    })
}

/// Releases one hold on those pages, unmapping the pages no hold keeps.
/// An error means the IOMMU may still reach them: the caller must not free
/// the memory.
pub fn release(phys: u64, bytes: u64) -> Result<(), &'static str> {
    with(|domain| {
        let Some(domain) = domain.as_mut() else {
            return Ok(());
        };
        let last = domain.refs.release(phys, bytes);
        if last.is_empty() {
            return Ok(());
        }
        for &page in &last {
            if let Err(e) = domain.table.unmap(&mut domain.frames, page, 1) {
                log!("iommu: page {page:#x} of the virtio domain did not unmap: {e:?}");
            }
        }
        let pde = !domain.frames.retired.is_empty();
        domain.invalidate(pde)?;
        for table in core::mem::take(&mut domain.frames.retired) {
            free(table, 1);
        }
        Ok(())
    })
}
