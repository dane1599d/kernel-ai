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
//! completed; memory the IOMMU may still reach is never freed. `iommu=on`
//! with no unit kept refuses every virtio device ([`admit`]).
//!
//! The HAL runs from `log!` too, with interrupts off: a virtio-gpu console's
//! flush shares its command page. That page is `dma_alloc` memory, held for
//! its lifetime, so the HAL shares it without calling here at all
//! (`virtio::hal`'s `HELD`): nothing on the log path reaches this lock or
//! the frame allocator. A call here with interrupts off is counted
//! ([`interrupts_off`]) and fails `net-static` under `iommu=on`.
//!
//! Under the lock nothing logs, takes or frees a frame ([`with`]): table
//! frames are taken before it, a reserve the hold draws on
//! ([`tables_for`]), and what is to be logged or freed is done once it is
//! dropped ([`After`]). Without a unit kept, a hold or release takes no lock.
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
use amdvi::domain::{Domain, Flush, HoldError, Stuck, tables_for};
use amdvi::dte::{DeviceEntry, ENTRY_BYTES};
use amdvi::event::Event;
use amdvi::pagetable::{DmaAlloc, MapError};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering, fence};
use spin::Mutex;
use x86_64::instructions::interrupts;

/// The domain every confined virtio device's entry names (1 is pass-through's).
const VIRTIO_DOMAIN: u16 = 2;
/// A 4-level table covers 48 bits of IOVA, so every physical address.
const LEVELS: u8 = 4;
/// Table frames kept for the next hold: what a page in a new 2 MiB, 1 GiB
/// and 512 GiB region needs.
const RESERVE: usize = LEVELS as usize - 1;

/// `iommu=on` was on the command line.
static ASKED: AtomicBool = AtomicBool::new(false);
/// A unit is kept: set once, after [`KEPT`] is.
static ON: AtomicBool = AtomicBool::new(false);
/// Calls that reached the lock or the frame allocator with interrupts off
/// once threads ran: the log path, which must never.
static INTERRUPTS_OFF: AtomicU64 = AtomicU64::new(0);
/// How many times a hold tops up the reserve before it maps with what it has.
const TOP_UPS: usize = 3;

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
    /// Zeroed table frames taken before the lock, for holds to map with.
    reserve: Vec<u64>,
}

// SAFETY: the unit's registers and memory are reached only under KEPT's lock.
unsafe impl Send for Kept {}

static KEPT: Mutex<Option<Kept>> = Mutex::new(None);

/// Counts a call made with interrupts off once threads run: none should be.
fn note_interrupts() {
    if threads::running() && !interrupts::are_enabled() {
        INTERRUPTS_OFF.fetch_add(1, Ordering::Relaxed);
    }
}

/// How many calls reached the domain's lock or its frames with interrupts
/// off (the log path) since boot: 0 unless the HAL's lock-free share broke.
pub fn interrupts_off() -> u64 {
    INTERRUPTS_OFF.load(Ordering::Relaxed)
}

/// Runs `f` under the lock, never preempted, as the HAL's pool is. Every
/// caller runs with interrupts on (the log path never gets here), and no
/// interrupt handler takes the lock. In `f` nothing logs, nor takes or
/// frees a frame through `memory::with`, whose holder may wait on this
/// CPU's TLB shootdown; only the heap's lock nests inside.
fn with<R>(f: impl FnOnce(&mut Option<Kept>) -> R) -> R {
    note_interrupts();
    threads::preempt_disable();
    let result = f(&mut KEPT.lock());
    threads::preempt_enable();
    result
}

/// What a call under the lock left for after it: a wait that did not
/// complete, a line, and table frames to free.
#[derive(Default)]
struct After {
    flush: Option<&'static str>,
    note: Option<&'static str>,
    /// Why a hold's map failed, logged with the note.
    error: Option<MapError>,
    free: Vec<u64>,
}

impl After {
    /// Logs and frees, once the lock is dropped.
    fn finish(self) {
        debug_assert!(
            self.free.is_empty() || !threads::running() || interrupts::are_enabled(),
            "iommu: tables freed with interrupts off"
        );
        if let Some(why) = self.flush {
            log!("iommu: an invalidation of the virtio domain did not complete: {why}");
        }
        if let Some(note) = self.note {
            log!("iommu: {note}");
        }
        if let Some(error) = self.error {
            log!("iommu: a hold in the virtio domain did not map: {error:?}");
        }
        for table in self.free {
            free(table, 1);
        }
    }
}

/// Page-table frames from the reserve taken before the lock, read and
/// written through the direct map.
struct Frames<'a> {
    reserve: &'a mut Vec<u64>,
}

impl DmaAlloc for Frames<'_> {
    fn alloc(&mut self) -> Option<u64> {
        self.reserve.pop()
    }

    /// Never called: `amdvi::domain` wraps this allocator in its own, which
    /// keeps the tables an unmap retires until a flush completes, and hands
    /// them back for [`After`] to free. A call here would be a table freed
    /// with no completed flush, so it panics rather than drop it silently.
    fn retire(&mut self, _phys: u64) {
        unreachable!("iommu: a table retired past amdvi::domain's free rule")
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

/// The unit's flush: INVALIDATE_IOMMU_PAGES over the domain with PDE, then
/// a COMPLETION_WAIT with a store of its own. Why the last one failed, for
/// after the lock.
struct Waits<'a> {
    unit: &'a mut Unit,
    waits: &'a mut u64,
    failed: Option<&'static str>,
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
            self.failed = Some(why);
        }
        done.is_ok()
    }
}

/// `iommu=on` is on the command line: from here every virtio device is
/// confined or refused, also if no unit is kept.
pub(super) fn ask() {
    ASKED.store(true, Ordering::Release);
}

/// `n` zeroed frames, or as many as memory had.
fn frames(n: usize) -> Vec<u64> {
    debug_assert!(
        n == 0 || !threads::running() || interrupts::are_enabled(),
        "iommu: table frames taken with interrupts off"
    );
    (0..n).map_while(|_| zeroed(1)).collect()
}

/// Keeps `unit` for confinement, described by `ivhd`: the virtio domain's
/// empty table is made, and no device names it yet.
pub(super) fn keep(unit: Unit, ivhd: Ivhd) -> Result<(), &'static str> {
    let mut reserve = frames(1 + RESERVE);
    let Ok(domain) = Domain::new(
        &mut Frames {
            reserve: &mut reserve,
        },
        LEVELS,
    ) else {
        for frame in reserve {
            free(frame, 1);
        }
        return Err("no memory for a page table");
    };
    with(|kept| {
        *kept = Some(Kept {
            unit,
            ivhd,
            domain,
            waits: 0,
            reserve,
        })
    });
    ON.store(true, Ordering::Release);
    Ok(())
}

/// Whether `iommu=on` kept a unit, so virtio devices are confined.
pub fn on() -> bool {
    ON.load(Ordering::Acquire)
}

/// Whether a virtio function with requester ID `device` (bus << 8 |
/// device << 3 | function) is driven, and whether to ack ACCESS_PLATFORM
/// (`offered` says if it offers it): [`amdvi::domain::admit`], with the
/// IVHD's entry for it and [`confine`].
pub fn admit(device: u16, offered: bool) -> Result<bool, &'static str> {
    let asked = ASKED.load(Ordering::Acquire);
    if !on() {
        return amdvi::domain::admit(asked, false, offered, None, || Ok(()));
    }
    let entry = with(|kept| {
        kept.as_ref()
            .and_then(|k| k.ivhd.device(device).map(|d| d.alias))
    });
    let listed = amdvi::domain::listed(device, entry);
    amdvi::domain::admit(true, true, offered, listed, || confine(device))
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
            failed: None,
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
/// mapping those not held yet. Nothing, and no lock, when no unit is kept.
pub fn hold(phys: u64, bytes: u64) -> Result<(), Unheld> {
    if !on() {
        return Ok(());
    }
    // The reserve must hold what this hold may map with. Checked under the
    // lock that maps, topped up outside it, and checked again: another hold
    // may have drawn on it meanwhile.
    let want = tables_for(phys, bytes, LEVELS);
    let mut fresh = Vec::new();
    let mut after = After::default();
    let mut top_ups = 0;
    let result = loop {
        let step = with(|kept| {
            let Some(kept) = kept.as_mut() else {
                after.free.append(&mut fresh);
                return Ok(Ok(()));
            };
            kept.reserve.append(&mut fresh);
            if kept.reserve.len() < want && top_ups < TOP_UPS {
                return Err(want - kept.reserve.len());
            }
            let mut waits = Waits {
                unit: &mut kept.unit,
                waits: &mut kept.waits,
                failed: None,
            };
            let mut frames = Frames {
                reserve: &mut kept.reserve,
            };
            let result = match kept.domain.hold(&mut frames, &mut waits, phys, bytes) {
                Ok(held) => {
                    // Mapped whatever the wait said: an IOMMU that kept a
                    // not-present copy may fault the device's first access.
                    if !held.flushed {
                        after.note = Some("the invalidation after a map did not complete");
                    }
                    after.free = held.free;
                    Ok(())
                }
                Err(HoldError::Undone { error, free }) => {
                    after.free = free;
                    after.error = Some(error);
                    Err(Unheld::Unmapped)
                }
                Err(HoldError::Stuck { error }) => {
                    after.error = Some(error);
                    Err(Unheld::Kept)
                }
            };
            after.flush = waits.failed;
            while kept.reserve.len() > RESERVE.max(want) {
                after.free.extend(kept.reserve.pop());
            }
            Ok(result)
        });
        match step {
            Ok(result) => break result,
            Err(short) => {
                top_ups += 1;
                fresh = frames(short);
            }
        }
    };
    after.finish();
    result
}

/// Releases one hold on those pages, unmapping the pages no hold keeps.
/// An error means the IOMMU may still reach them: the caller must not free
/// the memory.
pub fn release(phys: u64, bytes: u64) -> Result<(), &'static str> {
    if !on() {
        return Ok(());
    }
    let mut after = After::default();
    let result = with(|kept| {
        let Some(kept) = kept.as_mut() else {
            return Ok(());
        };
        let mut waits = Waits {
            unit: &mut kept.unit,
            waits: &mut kept.waits,
            failed: None,
        };
        let mut frames = Frames {
            reserve: &mut kept.reserve,
        };
        let result = match kept.domain.release(&mut frames, &mut waits, phys, bytes) {
            Ok(free) => {
                after.free = free;
                Ok(())
            }
            Err(Stuck::NotFlushed) => Err("the invalidation after an unmap did not complete"),
            Err(Stuck::NotUnmapped { free }) => {
                after.free = free;
                after.note = Some("a page of the virtio domain did not unmap");
                Err("a page did not unmap")
            }
        };
        after.flush = waits.failed;
        result
    });
    after.finish();
    result
}

/// Whether the virtio domain maps `phys`'s page; false with no unit kept.
pub fn mapped(phys: u64) -> bool {
    if !on() {
        return false;
    }
    with(|kept| {
        kept.as_mut().is_some_and(|k| {
            let frames = Frames {
                reserve: &mut k.reserve,
            };
            k.domain.mapped(&frames, phys)
        })
    })
}

/// The events the kept unit logged since the last call; none without it.
pub fn events() -> Result<Vec<Event>, &'static str> {
    with(|kept| match kept.as_ref() {
        Some(kept) => kept.unit.events(),
        None => Ok(Vec::new()),
    })
}
