//! A virtio PCI transport that writes the 64-bit queue addresses as two 32-bit
//! halves, as the VirtIO 1.2 spec requires of a driver (4.1.3.1). virtio-drivers
//! 0.13 writes each with one 64-bit store, which QEMU accepts and VirtualBox's
//! virtio-net never completes: the vCPU retries the store forever. Everything but
//! `queue_set` goes to the wrapped transport unchanged. It also gives one
//! queue an MSI-X entry ([`SplitTransport::route_queue`]): the network card's
//! receive queue, so frames raise an interrupt (P5 plan 3.2). And it keeps
//! where each queue's rings are, so a driver can read the published available
//! index and the device's `avail_event` there ([`SplitTransport::avail_idx`],
//! [`SplitTransport::avail_event`]).

use super::pci::EcamAccess;
use virtio_drivers::transport::pci::PciTransport;
use virtio_drivers::transport::pci::bus::{ConfigurationAccess, DeviceFunction};
use virtio_drivers::transport::{DeviceStatus, DeviceType, InterruptStatus, Transport};
use virtio_drivers::{PhysAddr, Result};
use zerocopy::{FromBytes, Immutable, IntoBytes};

/// Vendor-specific PCI capability, which virtio's structures are.
const CAP_VENDOR: u8 = 0x09;
/// The common configuration structure's `cfg_type`.
const COMMON_CFG: u8 = 1;
/// Offsets in the common configuration structure.
const MSIX_CONFIG: u64 = 16;
const QUEUE_SELECT: u64 = 22;
const QUEUE_SIZE: u64 = 24;
const QUEUE_MSIX_VECTOR: u64 = 26;
const QUEUE_ENABLE: u64 = 28;
const QUEUE_DESC: u64 = 32;
const QUEUE_DRIVER: u64 = 40;
const QUEUE_DEVICE: u64 = 48;
/// Bytes of it the driver writes.
pub const COMMON_CFG_BYTES: u64 = 56;
/// No MSI-X entry: the event is not signalled (VirtIO 1.2, 4.1.4.3).
const NO_VECTOR: u16 = 0xFFFF;
/// Queues whose rings are kept: the network card's two.
const KEPT_QUEUES: usize = 2;
/// VIRTIO_F_ACCESS_PLATFORM (VirtIO 1.2, 6): the device's DMA goes through
/// the platform's IOMMU.
const ACCESS_PLATFORM: u64 = 1 << 33;

/// Where a queue's rings are, physical, and its size.
#[derive(Clone, Copy)]
struct Rings {
    descriptors: u64,
    available: u64,
    used: u64,
    size: u32,
}

pub struct SplitTransport {
    inner: PciTransport,
    /// The common configuration structure, mapped uncached.
    common: u64,
    /// The queue given an MSI-X entry, and the entry.
    routed: Option<(u16, u16)>,
    /// Each kept queue's rings, physical, and its size.
    rings: [Option<Rings>; KEPT_QUEUES],
    /// Whether the device took that entry when the queue was set up.
    routed_taken: bool,
    /// The function's requester ID: bus << 8 | device << 3 | function.
    device_id: u16,
    /// Spike S07-2: whether its DMA is confined by the IOMMU, so
    /// ACCESS_PLATFORM is negotiated and each queue's rings are mapped.
    confined: bool,
}

/// Where `function`'s common configuration structure lies, from its
/// capabilities: the BAR it is in and its offset there, both as the device
/// says. The caller bounds them against that BAR before mapping anything.
pub fn common_cfg(ecam: &EcamAccess, function: DeviceFunction) -> Option<(u8, u64)> {
    let mut at = (ecam.read_word(function, 0x34) & 0xFC) as u8;
    for _ in 0..48 {
        if at == 0 {
            return None;
        }
        let header = ecam.read_word(function, at);
        let next = (header >> 8) as u8;
        if header as u8 == CAP_VENDOR && (header >> 24) as u8 == COMMON_CFG {
            // A capability placed so its fields run past the 256-byte header
            // is garbage, not an overflow.
            let bar = (ecam.read_word(function, at.checked_add(4)?) & 0xFF) as u8;
            let offset = u64::from(ecam.read_word(function, at.checked_add(8)?));
            return Some((bar, offset));
        }
        at = next & 0xFC;
    }
    None
}

impl SplitTransport {
    /// Wraps `inner`, whose common configuration is mapped at `common`;
    /// `device_id` is the function's requester ID.
    pub fn new(inner: PciTransport, common: u64, device_id: u16) -> Self {
        Self {
            inner,
            common,
            routed: None,
            routed_taken: false,
            rings: [None; KEPT_QUEUES],
            device_id,
            confined: false,
        }
    }

    /// Spike S07-2: confines the device's DMA to its own IOMMU domain when
    /// `iommu=spike` kept a unit and the device offers ACCESS_PLATFORM.
    /// Called before the driver's init: whether it was.
    pub fn confine(&mut self) -> core::result::Result<bool, &'static str> {
        if !super::iommu::spike_on() || self.inner.read_device_features() & ACCESS_PLATFORM == 0 {
            return Ok(false);
        }
        super::iommu::confine(self.device_id)?;
        self.confined = true;
        Ok(true)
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

    /// Spike S07-2: `queue`'s used index as the device last wrote it.
    pub fn used_idx(&self, queue: u16) -> Option<u16> {
        let rings = (*self.rings.get(usize::from(queue))?)?;
        // SAFETY: as in `avail_event`: the used ring's `idx` is inside a ring
        // the driver allocated in the direct map, 2-aligned.
        Some(unsafe { read_ring(rings.used + 2) })
    }

    /// Spike S07-2: points the buffer of the next descriptor the device will
    /// use on `queue` at `phys`, in the descriptor table the device reads
    /// only (the driver keeps its own copy, VirtQueue's shadow). The
    /// descriptor's index; None when the queue is not kept, holds no buffer
    /// the device has not used, or the next is indirect.
    pub fn redirect_next(&mut self, queue: u16, phys: u64) -> Option<u16> {
        let rings = (*self.rings.get(usize::from(queue))?)?;
        let size = u64::from(rings.size);
        // SAFETY: as in `avail_idx` and `avail_event`: the used ring's `idx`
        // and the available ring's `idx` and entries are inside rings the
        // driver allocated in the direct map, all 2-aligned.
        let (used, avail) = unsafe { (read_ring(rings.used + 2), read_ring(rings.available + 2)) };
        if used == avail {
            return None;
        }
        // SAFETY: entry `used % size` is inside the available ring.
        let head = unsafe { read_ring(rings.available + 4 + 2 * (u64::from(used) % size)) };
        if u64::from(head) >= size {
            return None;
        }
        // A descriptor is 16 bytes: addr, len, flags at 12 (VirtIO 1.2, 2.7.5).
        let at = crate::memory::hhdm() + rings.descriptors + 16 * u64::from(head);
        // SAFETY: descriptor `head` is inside the table the driver allocated in
        // the direct map, 16-aligned; the device reads it, so the accesses are
        // volatile.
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

    fn notify(&mut self, queue: u16) {
        self.inner.notify(queue)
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
        if self.confined {
            // The split rings' sizes (VirtIO 1.2, 2.7): the device reaches
            // them through the domain, at IOVA = physical address.
            let size = u64::from(size);
            super::iommu::map(descriptors, 16 * size);
            super::iommu::map(driver_area, 6 + 2 * size);
            super::iommu::map(device_area, 6 + 8 * size);
        }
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

/// The 16 bits at `phys` in a ring, through the direct map.
///
/// # Safety
/// `phys` must be a 2-aligned address inside a ring allocated in the direct map
/// and still in use.
unsafe fn read_ring(phys: u64) -> u16 {
    // SAFETY: the caller's.
    unsafe { ((crate::memory::hhdm() + phys) as *const u16).read_volatile() }
}
