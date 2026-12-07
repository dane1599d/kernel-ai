//! virtio block devices, polled.
//!
//! Each disk gets one staging buffer of [`STAGING_BYTES`], allocated once from
//! contiguous frames and used through the direct map, so the device moves data
//! in and out of it in place (see `hal.rs`). Every read and write is checked
//! against the disk and the buffer before it reaches the driver, which panics on
//! a length that is not a whole number of sectors. The disks go to `block`.
//! Under `iommu=on` the staging buffer is held in the virtio domain for good.

use super::hal::{self, KernelHal};
use super::split::SplitTransport;
use crate::{block, log, memory};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use mm::PAGE_SIZE;
use mm::bounce::{SLOT_BYTES, queue_slots};
use mm::dma::{self, ReadError, SECTOR};
use virtio_drivers::device::blk::VirtIOBlk;
use virtio_drivers::transport::Transport;

/// One disk's staging buffer, and so the most one read moves: 512 KiB.
pub const STAGING_BYTES: usize = 512 * 1024;
/// Sectors in one full read.
const MAX_SECTORS: u64 = STAGING_BYTES as u64 / SECTOR;
/// The device ID (serial) is at most this long.
const ID_LEN: usize = 20;
/// VIRTIO_BLK_F_FLUSH (VIRTIO 1.3 §5.2.3). virtio-drivers negotiates it when the
/// device offers it, but keeps the negotiated set private, and its `flush`
/// returns Ok without sending anything when it was not negotiated; so the kernel
/// reads the offer itself, before setting the device up (ADR 0004 §6).
const F_FLUSH: u64 = 1 << 9;
/// VIRTIO_BLK_F_BLK_SIZE (§5.2.3): `blk_size`, at config offset 20, is the
/// device's block. Requests still number 512-byte sectors, but QEMU refuses
/// one that is not whole blocks; virtio-drivers never reads it (G58).
const F_BLK_SIZE: u64 = 1 << 6;
const BLK_SIZE_AT: usize = 20;
/// Buffers one request shares: its header, its data and its status byte. The
/// data is always the staging buffer, used in place; the header (16 bytes), the
/// status, the device ID ([`ID_LEN`]) and an indirect list of one descriptor
/// per buffer are bounced, each within a slot.
const REQUEST_BUFFERS: u64 = 3;
/// Bytes in one split-queue descriptor (VIRTIO 1.3 §2.7.5).
const DESCRIPTOR_BYTES: u64 = 16;
const _: () =
    assert!(ID_LEN as u64 <= SLOT_BYTES && REQUEST_BUFFERS * DESCRIPTOR_BYTES <= SLOT_BYTES);

type Device = VirtIOBlk<KernelHal, SplitTransport>;

pub struct Disk {
    device: Device,
    /// The device ID QEMU sets with `serial=`.
    serial: String,
    sectors: u64,
    /// The device's block in 512-byte sectors: 1, or 8 for 4 KiB.
    block: u64,
    read_only: bool,
    /// Whether the device offered FLUSH, and so negotiated it.
    flush: bool,
    /// [`STAGING_BYTES`] of contiguous frames in the direct map, used by this disk
    /// alone and never freed (nor unmapped from the virtio domain).
    staging: &'static mut [u8],
}

// SAFETY: a Disk is only used under the block list's mutex, by one thread at a
// time; its registers and staging buffer are not tied to a particular CPU.
unsafe impl Send for Disk {}

impl Disk {
    fn new(mut transport: SplitTransport) -> Result<Disk, &'static str> {
        let features = transport.read_device_features();
        let flush = features & F_FLUSH != 0;
        let block = match features & F_BLK_SIZE != 0 {
            true => {
                let size: u32 = transport
                    .read_config_space(BLK_SIZE_AT)
                    .map_err(|_| "blk: cannot read blk_size")?;
                match size {
                    512 => 1,
                    4096 => 8,
                    _ => return Err("blk: a block size other than 512 or 4096 bytes"),
                }
            }
            false => 1,
        };
        // Setting up shares no buffer, so the slots are added after it, for the
        // depth the driver reports; with or without indirect descriptors,
        // whichever the device takes.
        let device = Device::new(transport).map_err(|_| "blk: virtio-blk setup failed")?;
        let depth = u64::from(device.virt_queue_size());
        let slots = hal::add_slots(queue_slots(depth, REQUEST_BUFFERS, true))
            .map_err(|_| "blk: no bounce slots for the disk's queue")?;
        match Self::with_device(device, block, flush) {
            Ok(disk) => {
                slots.keep();
                Ok(disk)
            }
            Err(error) => {
                // The device is gone, and with it every buffer it was shared.
                hal::give_back(slots);
                Err(error)
            }
        }
    }

    fn with_device(mut device: Device, block: u64, flush: bool) -> Result<Disk, &'static str> {
        device.disable_interrupts();
        let mut id = [0u8; ID_LEN];
        let serial = match device.device_id(&mut id) {
            Ok(len) => String::from_utf8_lossy(&id[..len.min(ID_LEN)]).into_owned(),
            Err(_) => String::new(),
        };
        let pages = STAGING_BYTES as u64 / PAGE_SIZE;
        let phys = memory::with(|m| m.allocate_contiguous(pages))
            .ok_or("blk: out of frames for a staging buffer")?;
        // SAFETY: the frames were just allocated for this disk alone, the direct map
        // covers them, and they are never freed, so the slice lives for good.
        let staging = unsafe {
            core::slice::from_raw_parts_mut((memory::hhdm() + phys) as *mut u8, STAGING_BYTES)
        };
        // Zeroed before the IOMMU maps it, so the device never reads the last
        // owner's bytes; then held in the virtio domain for good, so a read or
        // write shared in place maps nothing and needs no table frame.
        staging.fill(0);
        if let Err(unheld) = crate::iommu::domain::hold(phys, STAGING_BYTES as u64) {
            if unheld == crate::iommu::domain::Unheld::Unmapped {
                let _ = memory::with(|m| m.free_contiguous(phys, pages));
            }
            return Err("blk: the staging buffer does not map in the IOMMU");
        }
        Ok(Disk {
            sectors: device.capacity(),
            block,
            read_only: device.readonly(),
            flush,
            device,
            serial,
            staging,
        })
    }
}

impl block::Device for Disk {
    fn kind(&self) -> &'static str {
        "blk"
    }

    fn serial(&self) -> &str {
        &self.serial
    }

    /// Whether the device refuses writes (QEMU's read-only attach).
    fn read_only(&self) -> bool {
        self.read_only
    }

    fn sectors(&self) -> u64 {
        self.sectors
    }

    fn max_sectors(&self) -> u64 {
        MAX_SECTORS
    }

    fn block_sectors(&self) -> u64 {
        self.block
    }

    /// Reads `sectors` sectors from `sector` into the staging buffer.
    fn read(&mut self, sector: u64, sectors: u64) -> Result<&[u8], &'static str> {
        let bytes = dma::check_read(sector, sectors, self.sectors, STAGING_BYTES as u64).map_err(
            |error| match error {
                ReadError::Empty => "blk: a read of no sectors",
                ReadError::TooLong => "blk: a read longer than the staging buffer",
                ReadError::PastEnd => "blk: a read past the end of the disk",
            },
        )?;
        if !sector.is_multiple_of(self.block) || !sectors.is_multiple_of(self.block) {
            return Err("blk: a read of part of a block");
        }
        // Both fit: bytes is at most STAGING_BYTES, and sector is below capacity.
        let bytes = bytes as usize;
        let block = usize::try_from(sector).map_err(|_| "blk: sector number out of range")?;
        self.device
            .read_blocks(block, &mut self.staging[..bytes])
            .map_err(|_| "blk: the device failed a read")?;
        Ok(&self.staging[..bytes])
    }

    /// Copies `data` into the staging buffer and writes it from `sector`.
    fn write(&mut self, sector: u64, data: &[u8]) -> Result<(), &'static str> {
        if self.read_only {
            return Err("blk: the disk is read-only");
        }
        if !(data.len() as u64).is_multiple_of(SECTOR) {
            return Err("blk: a write of part of a sector");
        }
        let sectors = data.len() as u64 / SECTOR;
        let bytes = dma::check_read(sector, sectors, self.sectors, STAGING_BYTES as u64).map_err(
            |error| match error {
                ReadError::Empty => "blk: a write of no sectors",
                ReadError::TooLong => "blk: a write longer than the staging buffer",
                ReadError::PastEnd => "blk: a write past the end of the disk",
            },
        )? as usize;
        if !sector.is_multiple_of(self.block) || !sectors.is_multiple_of(self.block) {
            return Err("blk: a write of part of a block");
        }
        let block = usize::try_from(sector).map_err(|_| "blk: sector number out of range")?;
        self.staging[..bytes].copy_from_slice(data);
        self.device
            .write_blocks(block, &self.staging[..bytes])
            .map_err(|_| "blk: the device failed a write")
    }

    fn flush(&mut self) -> Result<(), &'static str> {
        if !self.flush {
            return Err("blk: the device offers no FLUSH");
        }
        self.device
            .flush()
            .map_err(|_| "blk: the device failed a flush")
    }

    /// virtio-blk says nothing of its cache unless it offers CONFIG_WCE, so the
    /// cache is taken to be volatile, and a write is atomic only per sector.
    fn info(&self) -> block::Info {
        block::Info {
            volatile_cache: true,
            flush: self.flush,
            atomic_sectors: 1,
        }
    }
}

/// Sets up each block device the probe found and hands it to `block`.
pub fn init(transports: Vec<SplitTransport>) {
    for transport in transports {
        match Disk::new(transport) {
            Ok(disk) => block::register(Box::new(disk)),
            Err(message) => log!("{message}"),
        }
    }
}
