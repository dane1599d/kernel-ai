//! NVMe disks, polled: QEMU's `-device nvme`, VirtualBox's NVMe controller, and
//! the SSDs of real PCs (P7). Each active namespace with 512-byte blocks becomes
//! one `block` disk, named by its controller's serial number. Writes go with
//! WRITE, and FLUSH empties the controller's volatile write cache if it has one
//! (VWC). Before power-off and reboot, [`shutdown`] tells each controller the
//! power is going (plan 6.4 H-2).

mod controller;
mod dma;

use crate::{block, hpet, log, memory};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use controller::Controller;
use dma::Page;
use mm::PAGE_SIZE;
use mm::dma::{ReadError, SECTOR, check_read};
use nvme::prp;
use spin::Mutex;

/// One disk's staging buffer, and so the most one read moves: 512 KiB.
pub(crate) const STAGING_BYTES: u64 = 512 * 1024;
/// BAR0 bytes mapped: the registers and the first doorbells.
const BAR_MAP_BYTES: u64 = 16 * 1024;
/// Namespaces taken from one controller at most.
const MAX_NAMESPACES: usize = 8;
/// How long [`shutdown`] waits for a controller's lock: a command another
/// thread holds it for ends within its own timeout, and a margin.
const LOCK_WAIT_NS: u64 = controller::COMMAND_TIMEOUT_NS + 5_000_000_000;
/// How long all of [`shutdown`] may take: a controller not reached by then
/// is left as it is.
const SHUTDOWN_NS: u64 = 180_000_000_000;

/// A controller that was brought up, for [`shutdown`].
struct Started {
    name: String,
    controller: Arc<Mutex<Controller>>,
    /// Its namespaces to FLUSH first: those taken, when it has a volatile
    /// write cache; none otherwise.
    flush: Vec<u32>,
    rtd3e_us: u32,
}

static STARTED: Mutex<Vec<Started>> = Mutex::new(Vec::new());

/// Takes `lock`, waiting at most [`LOCK_WAIT_NS`] and never past `until`.
fn lock_within<T>(lock: &Mutex<T>, until: u64) -> Option<spin::MutexGuard<'_, T>> {
    lock_until(lock, (hpet::nanos() + LOCK_WAIT_NS).min(until))
}

/// Takes `lock`, waiting until `deadline` at most. The callers take it with
/// interrupts on, so a holder preempted on this CPU runs on and lets go.
fn lock_until<T>(lock: &Mutex<T>, deadline: u64) -> Option<spin::MutexGuard<'_, T>> {
    loop {
        if let Some(held) = lock.try_lock() {
            return Some(held);
        }
        if hpet::nanos() > deadline {
            return None;
        }
        core::hint::spin_loop();
    }
}

/// Shuts every controller down before the machine is turned off or reset
/// (`efi::power_off_after_calls`, `efi::reset`, `efi::reset_after_calls`,
/// each before it turns interrupts off; not the fault path's
/// `efi::reset_after_fault`): FLUSH where there is a volatile write cache,
/// then a normal shutdown, abrupt if that does not finish in time
/// ([`nvme::shutdown`]), all within [`SHUTDOWN_NS`]. One line each:
/// "nvme: shutdown of <controller>: ...". A controller is touched no more
/// after it, and a second call does nothing.
pub fn shutdown() {
    let until = hpet::nanos() + SHUTDOWN_NS;
    // A second caller (POWER_OFF while an update resets, say) waits for the
    // first's shutdown, to the same deadline, and then finds nothing left.
    let Some(started) = lock_until(&STARTED, until) else {
        log!("nvme: shutdown: the controller list is held elsewhere; not shut down");
        return;
    };
    for each in started.iter() {
        if hpet::nanos() > until {
            log!(
                "nvme: shutdown of {}: out of time; not shut down",
                each.name
            );
            continue;
        }
        let Some(mut controller) = lock_within(&each.controller, until) else {
            log!(
                "nvme: shutdown of {}: a command holds it; not shut down",
                each.name
            );
            continue;
        };
        if let Some(report) = controller.shut_down(&each.flush, each.rtd3e_us, until) {
            log!("nvme: shutdown of {}: {report}", each.name);
        }
    }
}

/// An NVMe controller the PCI probe found, with its BAR0 assigned by firmware.
pub struct Function {
    /// Where it sits on the bus, for log lines.
    pub name: String,
    pub bar: u64,
    pub bar_len: u64,
    /// Turns the function's PCI bus mastering off.
    pub bus_master_off: Box<dyn Fn() + Send>,
}

struct Disk {
    controller: Arc<Mutex<Controller>>,
    nsid: u32,
    serial: String,
    /// Size in 512-byte sectors.
    sectors: u64,
    /// The namespace's blocks are `1 << shift` sectors: 0 for 512 bytes, 3 for
    /// 4 KiB (`nvme::blocks`).
    shift: u32,
    write_protected: bool,
    /// Bytes one READ or WRITE command may move: the controller's MDTS, capped by
    /// the staging buffer.
    max_transfer: u64,
    /// The controller has a volatile write cache.
    volatile_cache: bool,
    /// Sectors a write lands whole across a power failure.
    atomic_sectors: u64,
    staging: Page,
    prp_list: Page,
}

impl block::Device for Disk {
    fn kind(&self) -> &'static str {
        "nvme"
    }

    fn serial(&self) -> &str {
        &self.serial
    }

    fn sectors(&self) -> u64 {
        self.sectors
    }

    fn read_only(&self) -> bool {
        self.write_protected
    }

    fn max_sectors(&self) -> u64 {
        STAGING_BYTES / SECTOR
    }

    fn block_sectors(&self) -> u64 {
        1 << self.shift
    }

    fn read(&mut self, sector: u64, sectors: u64) -> Result<&[u8], &'static str> {
        let bytes =
            check_read(sector, sectors, self.sectors, STAGING_BYTES).map_err(
                |error| match error {
                    ReadError::Empty => "nvme: a read of no sectors",
                    ReadError::TooLong => "nvme: a read longer than the staging buffer",
                    ReadError::PastEnd => "nvme: a read past the end of the disk",
                },
            )?;
        self.transfer(sector, bytes, false)?;
        Ok(self.staging.bytes(bytes as usize))
    }

    /// Copies `data` into the staging buffer and writes it from `sector`.
    fn write(&mut self, sector: u64, data: &[u8]) -> Result<(), &'static str> {
        if self.write_protected {
            return Err("nvme: the namespace is write-protected");
        }
        if !(data.len() as u64).is_multiple_of(SECTOR) {
            return Err("nvme: a write of part of a sector");
        }
        let bytes = check_read(
            sector,
            data.len() as u64 / SECTOR,
            self.sectors,
            STAGING_BYTES,
        )
        .map_err(|error| match error {
            ReadError::Empty => "nvme: a write of no sectors",
            ReadError::TooLong => "nvme: a write longer than the staging buffer",
            ReadError::PastEnd => "nvme: a write past the end of the disk",
        })?;
        // A command that timed out may still be moving data through the staging
        // pages: do not write into them.
        if self.controller.lock().failed() {
            return Err("nvme: the controller was disabled after a command timed out");
        }
        self.staging.bytes_mut(bytes as usize).copy_from_slice(data);
        self.transfer(sector, bytes, true)
    }

    fn flush(&mut self) -> Result<(), &'static str> {
        self.controller.lock().flush(self.nsid)
    }

    /// FLUSH is a mandatory NVM command; without a volatile cache it has nothing
    /// to do.
    fn info(&self) -> block::Info {
        block::Info {
            volatile_cache: self.volatile_cache,
            flush: true,
            atomic_sectors: self.atomic_sectors,
        }
    }
}

impl Disk {
    /// Moves `bytes` between the staging buffer and the disk from `sector`, in
    /// commands of at most `max_transfer`. Both must be whole blocks.
    fn transfer(&mut self, sector: u64, bytes: u64, write: bool) -> Result<(), &'static str> {
        if nvme::blocks::lba_range(sector, bytes, self.shift).is_none() {
            return Err("nvme: a transfer of part of a block");
        }
        let mut done = 0;
        while done < bytes {
            let piece = (bytes - done).min(self.max_transfer);
            let phys = self.staging.phys + done;
            let prps = prp::describe(phys, piece, self.prp_list.phys)
                .map_err(|_| "nvme: a transfer the PRPs cannot describe")?;
            for index in 0..prps.list_len {
                self.prp_list.set_u64(index, prp::list_entry(phys, index));
            }
            // MDTS and the staging buffer are whole pages, so every piece is
            // whole blocks.
            let (lba, blocks) = nvme::blocks::lba_range(sector + done / SECTOR, piece, self.shift)
                .ok_or("nvme: a transfer of part of a block")?;
            let blocks = blocks as u32;
            let mut controller = self.controller.lock();
            if write {
                controller.write(self.nsid, lba, blocks, prps.prp1, prps.prp2)?;
            } else {
                controller.read(self.nsid, lba, blocks, prps.prp1, prps.prp2)?;
            }
            done += piece;
        }
        Ok(())
    }
}

/// Brings up each controller and hands its namespaces to `block`. A controller
/// that fails is logged, and the kernel runs on without it.
pub fn init(functions: Vec<Function>) {
    for function in functions {
        let name = function.name.clone();
        if let Err(message) = start(function) {
            log!("{message} ({name})");
        }
    }
}

fn start(function: Function) -> Result<(), &'static str> {
    let mapped = function.bar_len.min(BAR_MAP_BYTES);
    if mapped < PAGE_SIZE {
        return Err("nvme: BAR0 is smaller than a page");
    }
    let regs = memory::map_physical(function.bar, mapped, crate::virtio::hal::DEVICE)?;
    let mut controller = Controller::start(regs, mapped as usize, function.bus_master_off)?;
    let (major, minor, _) = controller.version();
    let id = controller.identify_controller()?;
    let serial = String::from_utf8_lossy(id.serial()).into_owned();
    log!(
        "nvme: {} is {:?}, serial {:?}, NVMe {major}.{minor}, MDTS {}, {}, AWUPF {} blocks",
        function.name,
        String::from_utf8_lossy(id.model()),
        serial,
        id.mdts,
        if id.volatile_cache {
            "volatile write cache"
        } else {
            "no volatile write cache"
        },
        id.atomic_blocks
    );
    controller.create_io_queues()?;
    let mut found = Vec::new();
    controller.each_namespace::<MAX_NAMESPACES>(id.namespaces, |nsid, ns| {
        if ns.metadata_bytes != 0 {
            log!(
                "nvme: namespace {nsid} carries {} bytes of metadata a block; only plain blocks are read",
                ns.metadata_bytes
            );
            return;
        }
        let Some(shift) = nvme::blocks::shift_for(ns.block_bytes) else {
            log!(
                "nvme: namespace {nsid} has {}-byte blocks; only 512 and 4096 are read",
                ns.block_bytes
            );
            return;
        };
        found.push((nsid, ns, shift));
    })?;
    let max_transfer = id.max_transfer(controller.min_page_shift(), STAGING_BYTES);
    let controller = Arc::new(Mutex::new(controller));
    let flush = match id.volatile_cache {
        true => found.iter().map(|(nsid, _, _)| *nsid).collect(),
        false => Vec::new(),
    };
    STARTED.lock().push(Started {
        name: function.name.clone(),
        controller: controller.clone(),
        flush,
        rtd3e_us: id.rtd3e_us,
    });
    for (nsid, ns, shift) in found {
        log!(
            "nvme: namespace {nsid}, {} blocks of {} bytes",
            ns.blocks,
            ns.block_bytes
        );
        block::register(Box::new(Disk {
            controller: controller.clone(),
            nsid,
            serial: serial.clone(),
            sectors: ns.blocks << shift,
            shift,
            write_protected: ns.write_protected,
            max_transfer,
            volatile_cache: id.volatile_cache,
            atomic_sectors: u64::from(id.atomic_blocks) << shift,
            staging: Page::contiguous(STAGING_BYTES / PAGE_SIZE)?,
            prp_list: Page::new()?,
        }));
    }
    Ok(())
}
