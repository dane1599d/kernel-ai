//! The `virtio_drivers::Hal` implementation: DMA memory and buffer sharing.
//!
//! The drivers hand `share` buffers from the kernel heap, from thread stacks, and
//! from boxed descriptor lists. None of those is in the direct map or physically
//! contiguous, so they are copied through ("bounced") a slot of the bounce pool
//! ([`mm::bounce`], P6 G66) that the device can address directly. A buffer that
//! lies wholly in the direct map, such as the block driver's staging buffer, is
//! already physically contiguous, and the device reads or writes it in place.
//!
//! `share` cannot fail: the queue notifies the device right after it. So it never
//! allocates. Each virtio wrapper calls [`add_slots`] at init for as many buffers
//! as its queues can hold shared at once ([`mm::bounce::queue_slots`]), and fails
//! its init if it cannot get them, giving back what it got when its init fails
//! later ([`give_back`]); and each bounces only buffers of at most
//! [`SLOT_BYTES`], which its own constants assert at compile time.
//!
//! With `iommu=on`, everything handed to a device is held in the virtio
//! domain ([`crate::iommu::domain`]) while the device has it: the bounce
//! slots for good, `dma_alloc` memory until `dma_dealloc`, and a buffer
//! shared in place until `unshare`. Memory the domain could not unmap is
//! never freed. Mapping a buffer shared in place can need a table frame;
//! without one, a buffer that fits a slot is bounced instead.
//!
//! A buffer shared in place inside `dma_alloc` memory, which the domain
//! holds until `dma_dealloc`, takes no hold of its own, and so no lock
//! ([`HELD`]): the virtio-gpu console's flush shares its command page from
//! `log!`, with interrupts off, where nothing may reach the domain's lock or
//! the frame allocator (round 153).

use crate::iommu::domain;
use crate::{log, memory, threads};
use alloc::vec::Vec;
use amdvi::regions::{Region, Regions};
use core::ptr::NonNull;
use core::sync::atomic::{AtomicU64, Ordering};
use mm::bounce::{BouncePool, SLOT_BYTES};
use spin::Mutex;
use virtio_drivers::{BufferDirection, Hal, PAGE_SIZE, PhysAddr};
use x86_64::structures::paging::PageTableFlags;

/// Uncached, writable, non-executable mapping for device registers.
pub const DEVICE: PageTableFlags = PageTableFlags::PRESENT
    .union(PageTableFlags::WRITABLE)
    .union(PageTableFlags::NO_CACHE)
    .union(PageTableFlags::WRITE_THROUGH)
    .union(PageTableFlags::NO_EXECUTE);

pub struct KernelHal;

/// Buffers handed to a device in place, without a bounce copy, since boot.
static IN_PLACE: AtomicU64 = AtomicU64::new(0);

/// How many buffers went to a device in place since boot.
pub fn in_place_shares() -> u64 {
    IN_PLACE.load(Ordering::Relaxed)
}

/// The `dma_alloc` memory the virtio domain holds, for [`KernelHal::share`]
/// to find without a lock. Under `iommu=on` an allocation that finds no free
/// entry fails, so no `dma_alloc` buffer is shared with a hold of its own.
static HELD: Regions<64> = Regions::new();

/// The bounce slots every wrapper added, shared by all of them: `share` does not
/// know which device it shares for.
static POOL: Mutex<BouncePool> = Mutex::new(BouncePool::new());

/// Slots per run of contiguous frames that [`add_slots`] asks for: 16 pages, so
/// a fragmented memory map still has room for them.
const RUN_SLOTS: u64 = 32;

/// The bounce slots one [`add_slots`] set aside: kept for good once the
/// wrapper is up ([`Slots::keep`]), or handed to [`give_back`] when its init
/// fails after all.
#[must_use]
pub struct Slots {
    /// Each run's first frame and its pages.
    runs: Vec<(u64, u64)>,
}

impl Slots {
    /// The wrapper is up: its slots stay in the pool for good.
    pub fn keep(self) {}
}

/// Sets aside `slots` more bounce slots for a wrapper's queues; an error (with
/// nothing added) when the frames or the pool's lists cannot be had.
pub fn add_slots(slots: u64) -> Result<Slots, &'static str> {
    let per_page = mm::PAGE_SIZE / SLOT_BYTES;
    let mut added = Slots { runs: Vec::new() };
    added
        .runs
        .try_reserve_exact(slots.div_ceil(RUN_SLOTS) as usize)
        .map_err(|_| "virtio: no room to note bounce slots")?;
    let mut left = slots;
    while left > 0 {
        let run = left.min(RUN_SLOTS);
        let pages = run.div_ceil(per_page);
        let Some(phys) = allocate(pages as usize) else {
            give_back(added);
            return Err("virtio: out of frames for bounce slots");
        };
        // SAFETY: the frames were just allocated and the direct map covers
        // them. Zeroed before the IOMMU maps them for good: a bounce copies
        // only a buffer's length, so a slot's tail would show a device the
        // last owner's bytes.
        unsafe { core::ptr::write_bytes(direct_map(phys), 0, (pages * mm::PAGE_SIZE) as usize) };
        if let Err(unheld) = domain::hold(phys, pages * mm::PAGE_SIZE) {
            if unheld == domain::Unheld::Unmapped {
                let _ = release(phys, pages as usize);
            }
            give_back(added);
            return Err("virtio: the bounce slots do not map in the IOMMU");
        }
        if with_pool(|pool| pool.add(phys, pages * per_page)).is_err() {
            // The frames were not handed out; give them back.
            free_run(phys, pages);
            give_back(added);
            return Err("virtio: the bounce pool cannot track more slots");
        }
        added.runs.push((phys, pages));
        left -= run;
    }
    Ok(added)
}

/// Takes `slots` out of the pool and frees their frames: the wrapper that added
/// them failed its init. A run with a slot still taken (a device that kept a
/// buffer) stays in the pool, and the log says so.
pub fn give_back(slots: Slots) {
    for (phys, pages) in slots.runs {
        match with_pool(|pool| pool.remove(phys)) {
            Ok(_) => free_run(phys, pages),
            Err(error) => log!("virtio: bounce slots at {phys:#x} kept ({error:?})"),
        }
    }
}

/// Frees a run of bounce frames out of the pool, once the IOMMU no longer
/// reaches it.
fn free_run(phys: u64, pages: u64) {
    if let Err(why) = domain::release(phys, pages * mm::PAGE_SIZE) {
        log!("virtio: the bounce frames at {phys:#x} are kept: {why}");
    } else if release(phys, pages as usize).is_err() {
        log!("virtio: cannot free the bounce frames at {phys:#x}");
    }
}

/// The bounce slots, and how many are free now.
pub fn bounce_slots() -> (usize, usize) {
    with_pool(|pool| (pool.slots(), pool.free()))
}

fn with_pool<R>(f: impl FnOnce(&mut BouncePool) -> R) -> R {
    // Never preempted holding the lock, so another thread on this CPU cannot
    // spin on it.
    threads::preempt_disable();
    let result = f(&mut POOL.lock());
    threads::preempt_enable();
    result
}

fn allocate(pages: usize) -> Option<u64> {
    memory::with(|m| m.allocate_contiguous(pages as u64))
}

fn release(phys: u64, pages: usize) -> Result<(), &'static str> {
    memory::with(|m| m.free_contiguous(phys, pages as u64))
}

fn direct_map(phys: u64) -> *mut u8 {
    (memory::hhdm() + phys) as *mut u8
}

/// The physical address of `buffer` when the device can use it in place.
fn in_place(buffer: NonNull<[u8]>) -> Option<u64> {
    let virt = buffer.cast::<u8>().as_ptr() as u64;
    mm::dma::direct_map_phys(
        virt,
        buffer.len() as u64,
        memory::hhdm(),
        memory::phys_end(),
    )
}

// SAFETY: dma_alloc returns fresh, zeroed, page-aligned, physically contiguous frames
// reachable through the direct map. share hands the device either the buffer itself,
// when it lies wholly in the direct map (where a virtual range is a physical range),
// or a bounce slot holding a copy of it: SLOT_BYTES within one page, set aside at a
// wrapper's init, and the caller's alone until unshare copies it back and returns it.
// So the device never sees memory that is not physically contiguous, nor another
// buffer's bytes.
unsafe impl Hal for KernelHal {
    fn dma_alloc(pages: usize, _direction: BufferDirection) -> (PhysAddr, NonNull<u8>) {
        let Some(phys) = allocate(pages) else {
            // Physical address 0 tells the driver the allocation failed (frame 0 is reserved).
            return (0, NonNull::dangling());
        };
        let virt = direct_map(phys);
        // SAFETY: the frames were just allocated and are mapped by the direct
        // map. Zeroed before the IOMMU maps them, so no device reads the last
        // owner's bytes.
        unsafe { core::ptr::write_bytes(virt, 0, pages * PAGE_SIZE) };
        if let Err(unheld) = domain::hold(phys, (pages * PAGE_SIZE) as u64) {
            match unheld {
                domain::Unheld::Unmapped => {
                    let _ = release(phys, pages);
                }
                domain::Unheld::Kept => {
                    log!("virtio: DMA frames at {phys:#x} are kept: unmapped but not flushed")
                }
            }
            return (0, NonNull::dangling());
        }
        // Noted after the hold, so a share found here is always mapped. Under
        // `iommu=on` one that cannot be noted is no allocation: its shares
        // would take holds of their own, and the console's from `log!`.
        if domain::on() && !Region::new(phys, pages as u64).is_some_and(|region| HELD.add(region)) {
            log!("virtio: no room to note DMA frames at {phys:#x}; the allocation fails");
            match domain::release(phys, (pages * PAGE_SIZE) as u64) {
                Ok(()) => {
                    let _ = release(phys, pages);
                }
                Err(why) => log!("virtio: DMA frames at {phys:#x} are kept: {why}"),
            }
            return (0, NonNull::dangling());
        }
        (
            phys,
            NonNull::new(virt).expect("direct-map address is not null"),
        )
    }

    unsafe fn dma_dealloc(phys: PhysAddr, _virt: NonNull<u8>, pages: usize) -> i32 {
        // Dropped before the unmap, so no share finds it once it may go.
        if let Some(region) = Region::new(phys, pages as u64) {
            HELD.remove(region);
        }
        if let Err(why) = domain::release(phys, (pages * PAGE_SIZE) as u64) {
            // The device may still reach them: kept, never reused.
            log!("virtio: DMA frames at {phys:#x} are kept: {why}");
            return 0;
        }
        match release(phys, pages) {
            Ok(()) => 0,
            Err(_) => -1,
        }
    }

    unsafe fn mmio_phys_to_virt(phys: PhysAddr, size: usize) -> NonNull<u8> {
        let virt = memory::map_physical(phys, size as u64, DEVICE)
            .expect("virtio: cannot map a device register region");
        NonNull::new(virt as *mut u8).expect("device window address is not null")
    }

    unsafe fn share(buffer: NonNull<[u8]>, _direction: BufferDirection) -> PhysAddr {
        let len = buffer.len();
        if let Some(phys) = in_place(buffer) {
            if HELD.covers(phys, len as u64) {
                IN_PLACE.fetch_add(1, Ordering::Relaxed);
                return phys;
            }
            if domain::hold(phys, len as u64).is_ok() {
                IN_PLACE.fetch_add(1, Ordering::Relaxed);
                return phys;
            }
            // A slot is mapped already; a larger buffer has nowhere to go.
            if len as u64 > SLOT_BYTES {
                panic!("virtio: a {len}-byte buffer shared in place does not map in the IOMMU");
            }
        }
        // Neither can happen while every wrapper keeps to its slots and refuses
        // larger buffers first (see the module's docs); the queue would notify the
        // device of whatever came back, so there is nothing safe to return.
        if len as u64 > SLOT_BYTES {
            panic!("virtio: a {len}-byte buffer to bounce, over the {SLOT_BYTES}-byte slots");
        }
        let Some(phys) = with_pool(BouncePool::take) else {
            panic!("virtio: every bounce slot is taken; a queue holds more than it added");
        };
        // Copied in for every direction, at most a slot: a device that writes
        // fewer bytes than the buffer holds leaves the caller's own there, as it
        // would in place, never a buffer an earlier share bounced through the slot.
        // SAFETY: the driver guarantees the buffer is valid for `len` bytes; the
        // slot is ours until `unshare` and at least that large.
        unsafe {
            core::ptr::copy_nonoverlapping(buffer.cast::<u8>().as_ptr(), direct_map(phys), len)
        };
        phys
    }

    unsafe fn unshare(phys: PhysAddr, buffer: NonNull<[u8]>, direction: BufferDirection) {
        // The same buffer gets the same answer as in `share`: used in place, there
        // is nothing to copy back or free.
        if in_place(buffer) == Some(phys) {
            if HELD.covers(phys, buffer.len() as u64) {
                return;
            }
            if let Err(why) = domain::release(phys, buffer.len() as u64) {
                log!("virtio: a buffer at {phys:#x} shared in place stays mapped: {why}");
            }
            return;
        }
        if !with_pool(|pool| pool.is_taken(phys)) {
            // Nothing to copy from: the slot may hold another buffer by now.
            log!("virtio: an unshare of {phys:#x} that is no taken bounce slot");
            return;
        }
        let len = buffer.len();
        if direction != BufferDirection::DriverToDevice {
            // SAFETY: `phys` came from `share` for this same buffer length, a slot
            // of at least that many bytes.
            unsafe {
                core::ptr::copy_nonoverlapping(direct_map(phys), buffer.cast::<u8>().as_ptr(), len)
            };
        }
        if let Err(error) = with_pool(|pool| pool.give(phys)) {
            log!("virtio: an unshare of {phys:#x} that is no taken bounce slot ({error:?})");
        }
    }
}
