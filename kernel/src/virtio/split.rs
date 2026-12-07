//! A virtio PCI transport that writes the 64-bit queue addresses as two 32-bit
//! halves, as the VirtIO 1.2 spec requires of a driver (4.1.3.1). virtio-drivers
//! 0.13 writes each with one 64-bit store, which QEMU accepts and VirtualBox's
//! virtio-net never completes: the vCPU retries the store forever. Everything
//! but `queue_set`, `notify` and the drop goes to the wrapped transport
//! unchanged. It also gives one queue an MSI-X entry
//! ([`SplitTransport::route_queue`]): the network card's receive queue, so
//! frames raise an interrupt (P5 plan 3.2). And it keeps
//! where each queue's rings are, so a driver can read the published available
//! index and the device's `avail_event` there ([`SplitTransport::avail_idx`],
//! [`SplitTransport::avail_event`]).
//!
//! Every virtio device has one, the disks and the virtio-rng too, for two more
//! things virtio-drivers does unchecked (bug hunt 7). Its notify indexes
//! the notify region by the device's `queue_notify_off` and unwraps; this one
//! checks the index ([`pci::virtio::notify_index`], H7-3). And its drop waits
//! for the device to read back a reset with no bound; this one waits
//! [`RESET_TIMEOUT_NS`], turns bus mastering off if the device has not reset by
//! then, and never runs the wrapped transport's drop (H7-4).

use super::pci::EcamAccess;
use crate::{hpet, log};
use core::mem::ManuallyDrop;
use core::sync::atomic::{AtomicBool, Ordering};
use pci::ConfigRegionAccess;
use pci::virtio::{bus_master_off, clears_bus_master, notify_index, reset_settled};
use virtio_drivers::transport::pci::PciTransport;
use virtio_drivers::transport::pci::bus::DeviceFunction;
use virtio_drivers::transport::{DeviceStatus, DeviceType, InterruptStatus, Transport};
use virtio_drivers::{PhysAddr, Result};
use zerocopy::{FromBytes, Immutable, IntoBytes};

/// Offsets in the common configuration structure.
const MSIX_CONFIG: u64 = 16;
const DEVICE_STATUS: u64 = 20;
const QUEUE_SELECT: u64 = 22;
const QUEUE_SIZE: u64 = 24;
const QUEUE_MSIX_VECTOR: u64 = 26;
const QUEUE_ENABLE: u64 = 28;
const QUEUE_NOTIFY_OFF: u64 = 30;
const QUEUE_DESC: u64 = 32;
const QUEUE_DRIVER: u64 = 40;
const QUEUE_DEVICE: u64 = 48;
/// No MSI-X entry: the event is not signalled (VirtIO 1.2, 4.1.4.3).
const NO_VECTOR: u16 = 0xFFFF;
/// Queues whose rings are kept: the network card's two.
const KEPT_QUEUES: usize = 2;
/// VIRTIO_F_ACCESS_PLATFORM (VirtIO 1.2, 6): the device's DMA goes through
/// the platform's IOMMU, so it uses the addresses the driver gives as IOVAs.
const ACCESS_PLATFORM: u64 = 1 << 33;
/// How long a reset is waited for before the device is given up (H7-4).
pub const RESET_TIMEOUT_NS: u64 = 100_000_000;
/// A notify outside the region has been logged.
static NOTIFY_REFUSED: AtomicBool = AtomicBool::new(false);

/// Where a device's queues are notified: its notify region, mapped uncached,
/// as much of it as is mapped, and `notify_off_multiplier`.
#[derive(Clone, Copy)]
pub struct Notify {
    pub base: u64,
    pub len: u64,
    pub multiplier: u32,
}

/// Where a queue's rings are, physical, and its size.
#[derive(Clone, Copy)]
struct Rings {
    descriptors: u64,
    available: u64,
    used: u64,
    size: u32,
}

pub struct SplitTransport {
    /// Never dropped: its drop only resets the device, unbounded.
    inner: ManuallyDrop<PciTransport>,
    /// The common configuration structure, mapped uncached.
    common: u64,
    notify: Notify,
    /// The function, to turn its bus mastering off.
    access: EcamAccess,
    function: DeviceFunction,
    /// The queue given an MSI-X entry, and the entry.
    routed: Option<(u16, u16)>,
    /// Each kept queue's rings, physical, and its size.
    rings: [Option<Rings>; KEPT_QUEUES],
    /// Whether the device took that entry when the queue was set up.
    routed_taken: bool,
    /// Whether `iommu=on` confined it, so ACCESS_PLATFORM is acked.
    confined: bool,
}

impl SplitTransport {
    /// Wraps `inner`, the transport of `function`, whose common configuration
    /// is mapped at `common` and its notify region at `notify`.
    pub fn new(
        inner: PciTransport,
        common: u64,
        notify: Notify,
        access: EcamAccess,
        function: DeviceFunction,
    ) -> Self {
        Self {
            inner: ManuallyDrop::new(inner),
            common,
            notify,
            access,
            function,
            routed: None,
            routed_taken: false,
            rings: [None; KEPT_QUEUES],
            confined: false,
        }
    }

    /// Under `iommu=on`, confines the device to the virtio domain before
    /// it is driven, so ACCESS_PLATFORM is acked; or refuses it, with a
    /// line saying why, so it is never driven on pass-through
    /// ([`crate::iommu::domain::admit`]). Without `iommu=on`, nothing.
    pub fn admit(mut self) -> core::result::Result<Self, &'static str> {
        let offered = self.inner.read_device_features() & ACCESS_PLATFORM != 0;
        let f = self.function;
        let (bus, device, function) = (f.bus, f.device, f.function);
        match crate::iommu::domain::admit(requester_id(f), offered) {
            Ok(confined) => {
                if confined {
                    log!("iommu: {bus:02x}:{device:02x}.{function} confined to the virtio domain");
                }
                self.confined = confined;
                Ok(self)
            }
            Err(why) => {
                log!("iommu: {bus:02x}:{device:02x}.{function} NOT DRIVEN under iommu=on: {why}");
                // Its entry is pass-through: it must master nothing, not
                // only be reset by the drop.
                if self.bus_master_off() {
                    log!(
                        "iommu: {bus:02x}:{device:02x}.{function} refused: its bus mastering off, read back"
                    );
                }
                Err("refused under iommu=on")
            }
        }
    }

    /// The device's `avail_event` for `queue`, the available index it wants to
    /// be notified of (VIRTIO_F_EVENT_IDX): the 16 bits after the used ring's
    /// entries (VirtIO 1.2, 2.7.8). None for a queue not set up or not kept.
    pub fn avail_event(&self, queue: u16) -> Option<u16> {
        let rings = (*self.rings.get(usize::from(queue))?)?;
        // SAFETY: the used ring was allocated by the driver's Hal::dma_alloc in
        // the direct map, `4 + 8 * size + 2` bytes at least, and lives while the
        // queue does; `avail_event` is 2-aligned. The device writes it, so the
        // read is volatile.
        Some(unsafe { read_ring(rings.used + 4 + 8 * u64::from(rings.size)) })
    }

    /// `queue`'s available index as the driver published it, the `idx` after
    /// the available ring's flags (VirtIO 1.2, 2.7.6): what the device reads,
    /// not a copy the driver keeps beside it (#1623's review). None for a
    /// queue not set up or not kept.
    pub fn avail_idx(&self, queue: u16) -> Option<u16> {
        let rings = (*self.rings.get(usize::from(queue))?)?;
        // SAFETY: the available ring was allocated by the driver's
        // Hal::dma_alloc in the direct map, `4 + 2 * size` bytes at least, and
        // lives while the queue does; `idx` is 2-aligned.
        Some(unsafe { read_ring(rings.available + 2) })
    }

    /// The function's requester ID, as the IOMMU's events name it.
    pub fn requester(&self) -> u16 {
        requester_id(self.function)
    }

    /// `iommu=on`'s canary ([`crate::net::canary`]): points the buffer of
    /// the next descriptor the device will use on `queue` at `phys`, in the
    /// descriptor table the device reads only. The driver keeps its own copy
    /// of each descriptor (VirtQueue's shadow), so nothing it frees or
    /// copies back moves. The descriptor's index; None when the queue is not
    /// kept, holds no buffer the device has not used, or the next is
    /// indirect, or when the device is not confined.
    pub fn redirect_next(&mut self, queue: u16, phys: u64) -> Option<u16> {
        // Unconfined, the device would write straight into `phys`.
        if !self.confined {
            return None;
        }
        let rings = (*self.rings.get(usize::from(queue))?)?;
        let size = u64::from(rings.size);
        // SAFETY: as in `avail_idx` and `avail_event`: the used ring's `idx`
        // and the available ring's `idx` are inside rings the driver
        // allocated in the direct map, 2-aligned.
        let (used, avail) = unsafe { (read_ring(rings.used + 2), read_ring(rings.available + 2)) };
        if used == avail || size == 0 {
            return None;
        }
        // SAFETY: entry `used % size` is inside the available ring.
        let head = unsafe { read_ring(rings.available + 4 + 2 * (u64::from(used) % size)) };
        if u64::from(head) >= size {
            return None;
        }
        // A descriptor is 16 bytes: addr, len, flags at 12 (VirtIO 1.2, 2.7.5).
        let at = crate::memory::hhdm() + rings.descriptors + 16 * u64::from(head);
        // SAFETY: descriptor `head` is inside the table the driver allocated
        // in the direct map, 16-aligned; the device reads it, so the accesses
        // are volatile.
        unsafe {
            if ((at + 12) as *const u16).read_volatile() & 4 != 0 {
                return None;
            }
            (at as *mut u64).write_volatile(phys);
        }
        Some(head)
    }

    /// Gives `queue` MSI-X table entry `entry` when it is set up; every other
    /// queue and the configuration change get none. MSI-X must be on.
    pub fn route_queue(&mut self, queue: u16, entry: u16) {
        self.routed = Some((queue, entry));
    }

    /// Whether the routed queue was set up with its entry: the device reads
    /// back NO_VECTOR when it could not take it.
    pub fn routed(&self) -> bool {
        self.routed_taken
    }

    /// Whether queues `0..queues` each have a `queue_notify_off` inside the
    /// notify region, checked once before the driver sets them up (H7-3).
    pub fn notify_offsets_fit(&mut self, queues: u16) -> bool {
        (0..queues).all(|queue| self.notify_at(queue).is_some())
    }

    /// Where in the notify region `queue` is notified, if inside it.
    fn notify_at(&mut self, queue: u16) -> Option<u64> {
        self.write16(QUEUE_SELECT, queue);
        let off = self.read16(QUEUE_NOTIFY_OFF);
        notify_index(off, self.notify.multiplier, self.notify.len)
    }

    /// Turns the function's bus mastering off and reads it back
    /// ([`bus_master_off`]): whether it reads 0, logged when not.
    fn bus_master_off(&self) -> bool {
        let f = self.function;
        let address = pci::PciAddress::new(0, f.bus, f.device, f.function);
        // SAFETY: offset 0x04 of this function's configuration space, the
        // command and status registers.
        let off = bus_master_off(
            || unsafe { self.access.read(address, 0x04) },
            // SAFETY: as above.
            |value| unsafe { self.access.write(address, 0x04, value) },
        );
        if !off {
            log!("virtio: {f}'s bus mastering reads back on after it was turned off");
        }
        off
    }

    fn write16(&mut self, offset: u64, value: u16) {
        // SAFETY: `common` maps the device's common configuration structure for at
        // least COMMON_CFG_BYTES, uncached, and every offset used is inside it.
        unsafe { ((self.common + offset) as *mut u16).write_volatile(value) }
    }

    fn read16(&self, offset: u64) -> u16 {
        // SAFETY: as in write16.
        unsafe { ((self.common + offset) as *const u16).read_volatile() }
    }

    fn write64(&mut self, offset: u64, value: u64) {
        // SAFETY: as in write16; the two halves are 4-aligned like the field.
        unsafe {
            ((self.common + offset) as *mut u32).write_volatile(value as u32);
            ((self.common + offset + 4) as *mut u32).write_volatile((value >> 32) as u32);
        }
    }
}

impl Transport for SplitTransport {
    fn device_type(&self) -> DeviceType {
        self.inner.device_type()
    }

    fn read_device_features(&mut self) -> u64 {
        self.inner.read_device_features()
    }

    fn write_driver_features(&mut self, driver_features: u64) {
        let platform = if self.confined { ACCESS_PLATFORM } else { 0 };
        self.inner.write_driver_features(driver_features | platform)
    }

    fn max_queue_size(&mut self, queue: u16) -> u32 {
        self.inner.max_queue_size(queue)
    }

    /// As virtio-drivers notifies, with the index checked: a device whose
    /// `queue_notify_off` moved outside the region after setup is not
    /// notified, and the request waits on it.
    fn notify(&mut self, queue: u16) {
        match self.notify_at(queue) {
            // SAFETY: `notify.base` maps `notify.len` bytes of the notify region
            // uncached, and the 16 bits at `at` are inside it and 2-aligned.
            Some(at) => unsafe { ((self.notify.base + at) as *mut u16).write_volatile(queue) },
            None if !NOTIFY_REFUSED.swap(true, Ordering::Relaxed) => {
                log!("virtio: a queue's notify offset lies outside its region; not notified")
            }
            None => {}
        }
    }

    fn get_status(&self) -> DeviceStatus {
        self.inner.get_status()
    }

    fn set_status(&mut self, status: DeviceStatus) {
        self.inner.set_status(status)
    }

    fn set_guest_page_size(&mut self, guest_page_size: u32) {
        self.inner.set_guest_page_size(guest_page_size)
    }

    fn requires_legacy_layout(&self) -> bool {
        self.inner.requires_legacy_layout()
    }

    fn queue_set(
        &mut self,
        queue: u16,
        size: u32,
        descriptors: PhysAddr,
        driver_area: PhysAddr,
        device_area: PhysAddr,
    ) {
        self.write16(QUEUE_SELECT, queue);
        self.write16(QUEUE_SIZE, size as u16);
        if let Some((routed, entry)) = self.routed {
            self.write16(MSIX_CONFIG, NO_VECTOR);
            let vector = if routed == queue { entry } else { NO_VECTOR };
            self.write16(QUEUE_MSIX_VECTOR, vector);
            if routed == queue {
                self.routed_taken = self.read16(QUEUE_MSIX_VECTOR) == entry;
            }
        }
        self.write64(QUEUE_DESC, descriptors);
        self.write64(QUEUE_DRIVER, driver_area);
        self.write64(QUEUE_DEVICE, device_area);
        if let Some(kept) = self.rings.get_mut(usize::from(queue)) {
            *kept = Some(Rings {
                descriptors,
                available: driver_area,
                used: device_area,
                size,
            });
        }
        self.write16(QUEUE_ENABLE, 1);
    }

    fn queue_unset(&mut self, queue: u16) {
        if let Some(kept) = self.rings.get_mut(usize::from(queue)) {
            *kept = None;
        }
        self.inner.queue_unset(queue)
    }

    fn queue_used(&mut self, queue: u16) -> bool {
        self.inner.queue_used(queue)
    }

    fn ack_interrupt(&mut self) -> InterruptStatus {
        self.inner.ack_interrupt()
    }

    fn read_config_generation(&self) -> u32 {
        self.inner.read_config_generation()
    }

    fn read_config_space<T: FromBytes + IntoBytes>(&self, offset: usize) -> Result<T> {
        self.inner.read_config_space(offset)
    }

    fn write_config_space<T: IntoBytes + Immutable>(
        &mut self,
        offset: usize,
        value: T,
    ) -> Result<()> {
        self.inner.write_config_space(offset, value)
    }
}

impl Drop for SplitTransport {
    /// Resets the device, waiting at most [`RESET_TIMEOUT_NS`] for it to read
    /// back 0; one that does not has its bus mastering turned off, so it does
    /// no more DMA into memory the driver may free (H7-4). So does a confined
    /// one whatever the reset did: its entry still names the virtio domain,
    /// and it is never driven again ([`clears_bus_master`]).
    fn drop(&mut self) {
        let status = self.common + DEVICE_STATUS;
        // SAFETY: `device_status` is a byte of the common configuration
        // structure, which `common` maps uncached.
        unsafe { (status as *mut u8).write_volatile(0) };
        // SAFETY: as above.
        let read = || unsafe { (status as *const u8).read_volatile() };
        let settled = reset_settled(read, hpet::nanos, RESET_TIMEOUT_NS);
        if !clears_bus_master(self.confined, settled) {
            return;
        }
        let off = self.bus_master_off();
        let f = self.function;
        if !settled {
            let state = if off {
                "is off"
            } else {
                "could not be turned off"
            };
            log!(
                "virtio: {f} did not reset within {} ms; its bus mastering {state}",
                RESET_TIMEOUT_NS / 1_000_000
            );
        } else if off {
            log!("virtio: {f} dropped: reset, and its bus mastering off, read back");
        }
    }
}

/// `function`'s requester ID, as the IOMMU's device table indexes it:
/// bus << 8 | device << 3 | function.
fn requester_id(function: DeviceFunction) -> u16 {
    u16::from(function.bus) << 8 | u16::from(function.device) << 3 | u16::from(function.function)
}

/// The 16 bits at `phys` in a ring, through the direct map.
///
/// # Safety
/// `phys` must be a 2-aligned address inside a ring allocated in the direct map
/// and still in use.
unsafe fn read_ring(phys: u64) -> u16 {
    // SAFETY: the caller's.
    unsafe { ((crate::memory::hhdm() + phys) as *const u16).read_volatile() }
}
