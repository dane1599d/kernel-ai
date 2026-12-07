//! PCIe configuration access through the ECAM windows from the MCFG table, the
//! walk over every bus behind each window (the `pci` crate), and the binding of
//! each function to its driver from `devmatch`'s table: the virtio network card,
//! block devices and GPU, the NVMe controllers, the xHCI (USB 3) controllers
//! and the i6300esb watchdog.

use super::hal::{DEVICE, KernelHal};
use super::split::{Notify, SplitTransport};
use crate::devices::{Outcome, error};
use crate::{log, memory};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::vec::Vec;
use devmatch::{Ids, Override};
use spin::Mutex;
use virtio_drivers::transport::DeviceType;
use virtio_drivers::transport::pci::PciTransport;
use virtio_drivers::transport::pci::bus::{
    BarInfo, Command, ConfigurationAccess, DeviceFunction, PciRoot,
};

/// The virtual address of each (segment, bus) mapped so far: one bus is 1 MiB
/// of ECAM, mapped the first time the walk or a driver reaches it.
static MAPPED: Mutex<BTreeMap<(u16, u8), u64>> = Mutex::new(BTreeMap::new());

/// Configuration space for one MCFG window.
#[derive(Clone, Copy)]
pub struct EcamAccess {
    /// Where bus 0 would be, even if the window starts at a later bus.
    base: u64,
    segment: u16,
    start_bus: u8,
    end_bus: u8,
}

impl EcamAccess {
    fn new(window: &acpitables::Ecam) -> EcamAccess {
        EcamAccess {
            base: window.base,
            segment: window.segment,
            start_bus: window.start_bus,
            end_bus: window.end_bus,
        }
    }

    /// Where `offset` of a function's configuration space is mapped, mapping its
    /// bus first if need be.
    fn address(&self, bus: u8, device: u8, function: u8, offset: u16) -> Option<u64> {
        let in_window = (self.start_bus..=self.end_bus).contains(&bus);
        if !in_window || device >= 32 || function >= 8 || offset >= 4096 {
            return None;
        }
        let mut mapped = MAPPED.lock();
        let bus_base = match mapped.get(&(self.segment, bus)) {
            Some(&base) => base,
            None => {
                let phys = self.base.checked_add(u64::from(bus) << 20)?;
                let base = memory::map_physical(phys, 1 << 20, DEVICE).ok()?;
                mapped.insert((self.segment, bus), base);
                base
            }
        };
        Some(
            bus_base
                + ((u64::from(device) << 15)
                    | (u64::from(function) << 12)
                    | u64::from(offset & 0xFFC)),
        )
    }

    fn load(address: Option<u64>) -> u32 {
        match address {
            // SAFETY: the address lies in an uncached ECAM bus mapped by `address`.
            Some(address) => unsafe { (address as *const u32).read_volatile() },
            None => u32::MAX,
        }
    }

    fn store(address: Option<u64>, data: u32) {
        if let Some(address) = address {
            // SAFETY: as in load.
            unsafe { (address as *mut u32).write_volatile(data) }
        }
    }
}

impl ConfigurationAccess for EcamAccess {
    fn read_word(&self, f: DeviceFunction, offset: u8) -> u32 {
        Self::load(self.address(f.bus, f.device, f.function, offset.into()))
    }

    fn write_word(&mut self, f: DeviceFunction, offset: u8, data: u32) {
        Self::store(
            self.address(f.bus, f.device, f.function, offset.into()),
            data,
        );
    }

    unsafe fn unsafe_clone(&self) -> Self {
        *self
    }
}

impl pci::ConfigRegionAccess for EcamAccess {
    unsafe fn read(&self, a: pci::PciAddress, offset: u16) -> u32 {
        Self::load(self.address(a.bus(), a.device(), a.function(), offset))
    }

    unsafe fn write(&self, a: pci::PciAddress, offset: u16, value: u32) {
        Self::store(
            self.address(a.bus(), a.device(), a.function(), offset),
            value,
        );
    }
}

/// The vendor and device ID of segment 0's function `bdf` (bus << 8 |
/// device << 3 | function), or `None` when no window holds it or nothing
/// answers there.
pub(crate) fn ids(platform: &acpitables::Platform, bdf: u16) -> Option<(u16, u16)> {
    let (bus, device, function) = ((bdf >> 8) as u8, (bdf >> 3 & 31) as u8, (bdf & 7) as u8);
    let window = platform
        .ecam
        .iter()
        .find(|w| w.segment == 0 && (w.start_bus..=w.end_bus).contains(&bus))?;
    let word = EcamAccess::load(EcamAccess::new(window).address(bus, device, function, 0));
    match word as u16 {
        0xffff => None,
        vendor => Some((vendor, (word >> 16) as u16)),
    }
}

/// The devices the drivers take, each with its transport or BAR set up.
pub struct Found {
    /// The first network card; any other is left alone.
    pub net: Option<SplitTransport>,
    /// The network card's receive vector, when MSI-X is on.
    pub net_vector: Option<u8>,
    /// A network card was there, but its transport could not be set up.
    pub net_failed: bool,
    /// Every block device, in bus order.
    pub disks: Vec<SplitTransport>,
    /// The first virtio-gpu; any other is left alone.
    pub gpu: Option<SplitTransport>,
    /// The first virtio-rng, for ENTROPY; any other is left alone.
    pub rng: Option<SplitTransport>,
    /// Every NVMe controller, in bus order.
    pub nvme: Vec<crate::nvme::Function>,
    /// Every xHCI controller, in bus order.
    pub usb: Vec<crate::usb::Function>,
    /// Every HD Audio controller, in bus order.
    pub hda: Vec<crate::hda::Function>,
}

/// Walks every bus of every MCFG window once and sets up each function that
/// `devmatch` gives a driver, unless `drv=` on `cmdline` turns that driver off.
pub fn probe(platform: &acpitables::Platform, cmdline: &str) -> Result<Found, &'static str> {
    if platform.ecam.is_empty() {
        return Err("pci: no PCIe configuration window (MCFG)");
    }
    let drv = devmatch::drv_value(cmdline);
    let mut found = Found {
        net: None,
        net_vector: None,
        net_failed: false,
        disks: Vec::new(),
        gpu: None,
        rng: None,
        nvme: Vec::new(),
        usb: Vec::new(),
        hda: Vec::new(),
    };
    for window in &platform.ecam {
        let access = EcamAccess::new(window);
        let functions = pci::walk(&access, window.segment, window.start_bus, window.end_bus);
        log!(
            "pci: segment {} buses {:02x}-{:02x}: {} functions",
            window.segment,
            window.start_bus,
            window.end_bus,
            functions.len()
        );
        let mut root = PciRoot::new(access);
        for f in functions {
            let ids = Ids {
                vendor: f.vendor,
                device: f.device,
                class: f.class,
            };
            let Some(row) = devmatch::lookup(devmatch::TABLE, ids) else {
                continue;
            };
            let at = DeviceFunction {
                bus: f.address.bus(),
                device: f.address.device(),
                function: f.address.function(),
            };
            match devmatch::override_for(drv, row.driver) {
                Some(Override::Off) => {
                    log!("pci: {} at {at} is off (drv=)", row.driver);
                    continue;
                }
                Some(Override::User) => {
                    log!(
                        "pci: {} has no ring-3 host yet; it stays in the kernel",
                        row.driver
                    );
                }
                Some(Override::Kernel) | None => {}
            }
            if window.segment != 0 {
                log!(
                    "pci: {} at segment {} {at}: only segment 0 is bound yet",
                    row.driver,
                    window.segment
                );
                continue;
            }
            if let Some(outcome) = bind(&mut found, &mut root, &access, row.driver, at, ids) {
                crate::devices::bind(&f, row.driver, outcome);
            }
        }
    }
    Ok(found)
}

/// Sets up the function at `at` for `driver`, and says how that went for its
/// device record; `None` for a function no driver took.
fn bind(
    found: &mut Found,
    root: &mut PciRoot<EcamAccess>,
    access: &EcamAccess,
    driver: &'static str,
    at: DeviceFunction,
    ids: Ids,
) -> Option<Outcome> {
    if driver == "i6300esb" {
        let config = access.address(at.bus, at.device, at.function, 0);
        // The watchdog does no DMA: memory decoding alone.
        let bound = memory_bar0(root, access, at, false).and_then(|(bar, bar_len)| {
            let config = config.ok_or("its configuration space is not mapped")?;
            let state = crate::watchdog::bind(config, bar, bar_len)?;
            Ok((bar, state))
        });
        return Some(match bound {
            Ok((bar, state)) => {
                log!("pci: {driver} at {at}, BAR0 {bar:#x}: the watchdog, {state}");
                Outcome::Running(None)
            }
            Err(message) => {
                log!("pci: {driver} at {at}: {message}");
                Outcome::Failed(error::BAR)
            }
        });
    }
    if driver == "hda" {
        return Some(match memory_bar0(root, access, at, true) {
            Ok((bar, bar_len)) => {
                // ADR 0007 section 4: MSI, else polled; never INTx.
                let vector = match enable_msi(access, at, crate::hda::on_interrupt) {
                    Ok(vector) => Some(vector),
                    Err(why) => {
                        log!("pci: {driver} at {at}: {why}; polled");
                        None
                    }
                };
                log!(
                    "pci: {driver} at {at} (id {:04x}:{:04x}), BAR0 {bar:#x} ({} KiB)",
                    ids.vendor,
                    ids.device,
                    bar_len / 1024
                );
                found.hda.push(crate::hda::Function {
                    name: format!("{at}"),
                    bar,
                    bar_len,
                    vector,
                });
                match vector {
                    Some(vector) => Outcome::RunningMsi(vector),
                    None => Outcome::Running(None),
                }
            }
            Err(message) => {
                log!("pci: {driver} at {at}: {message}");
                Outcome::Failed(error::BAR)
            }
        });
    }
    if matches!(driver, "nvme" | "xhci") {
        return match memory_bar0(root, access, at, true) {
            Ok((bar, bar_len)) => {
                log!(
                    "pci: {driver} at {at}, BAR0 {bar:#x} ({} KiB)",
                    bar_len / 1024
                );
                let name = format!("{at}");
                match driver {
                    "nvme" => {
                        let access = *access;
                        found.nvme.push(crate::nvme::Function {
                            name,
                            bar,
                            bar_len,
                            bus_master_off: Box::new(move || {
                                let mut root = PciRoot::new(access);
                                let (_, command) = root.get_status_command(at);
                                root.set_command(at, command - Command::BUS_MASTER);
                            }),
                        });
                        Some(Outcome::Running(None))
                    }
                    _ => {
                        let vector = match enable_msix(root, access, at, crate::usb::on_interrupt) {
                            Ok(vector) => Some(vector),
                            Err(why) => {
                                log!("pci: {driver} at {at}: {why}; polled from the timer");
                                None
                            }
                        };
                        let function = crate::usb::Function {
                            name,
                            bar,
                            bar_len,
                            vector,
                        };
                        found.usb.push(function);
                        Some(Outcome::Running(vector))
                    }
                }
            }
            Err(message) => {
                log!("pci: {driver} at {at}: {message}");
                Some(Outcome::Failed(error::BAR))
            }
        };
    }
    let kind = match driver {
        "virtio-net" => DeviceType::Network,
        "virtio-gpu" => DeviceType::GPU,
        "virtio-blk" => DeviceType::Block,
        "virtio-rng" => DeviceType::EntropySource,
        _ => {
            log!("pci: no kernel driver called {driver} for {at}");
            return None;
        }
    };
    if kind == DeviceType::Network && found.net.is_some() {
        log!("pci: ignoring a second virtio network card at {at}");
        return None;
    }
    if kind == DeviceType::EntropySource && found.rng.is_some() {
        log!("pci: ignoring a second virtio-rng at {at}");
        return None;
    }
    if kind == DeviceType::GPU && found.gpu.is_some() {
        log!("pci: ignoring a second virtio-gpu at {at}");
        return None;
    }
    log!("pci: {driver} at {at} (id 1af4:{:04x})", ids.device);
    // Firmware assigned the BARs; make sure the device decodes them. It may
    // DMA only once its transport is set up and admitted: nothing before
    // that uses DMA, and a function that fails there (or is refused under
    // iommu=on) never masters at all, whatever firmware left set.
    let (_, command) = root.get_status_command(at);
    root.set_command(at, (command | Command::MEMORY_SPACE) - Command::BUS_MASTER);
    let mut transport = match virtio_transport(root, access, at, kind) {
        Ok(transport) => {
            let (_, command) = root.get_status_command(at);
            root.set_command(at, command | Command::BUS_MASTER);
            transport
        }
        Err(message) => {
            log!("pci: {driver} at {at}: {message}");
            found.net_failed |= kind == DeviceType::Network;
            return Some(Outcome::Failed(error::TRANSPORT));
        }
    };
    match kind {
        DeviceType::Network => {
            match enable_msix(root, access, at, crate::net::on_interrupt) {
                Ok(vector) => {
                    transport.route_queue(crate::net::RECEIVE_QUEUE, 0);
                    found.net_vector = Some(vector);
                }
                Err(why) => log!("pci: {driver} at {at}: {why}; polled"),
            }
            found.net = Some(transport);
            return Some(Outcome::Running(found.net_vector));
        }
        DeviceType::GPU => found.gpu = Some(transport),
        DeviceType::EntropySource => found.rng = Some(transport),
        _ => found.disks.push(transport),
    }
    Some(Outcome::Running(None))
}

/// The most of a notify region mapped: far more than QEMU uses, a page per queue
/// for the few queues a driver here sets up.
const NOTIFY_MAP_BYTES: u64 = 64 * 1024;

/// The transport of a virtio function, once its capabilities and its queues'
/// notify offsets are checked: virtio-drivers' own `PciTransport::new` and
/// notify trust them (bug hunt 7, H7-1 to H7-3), and admitted under
/// `iommu=on` ([`SplitTransport::admit`]). A transport refused after it was
/// made is dropped with a bounded reset (H7-4).
fn virtio_transport(
    root: &mut PciRoot<EcamAccess>,
    access: &EcamAccess,
    at: DeviceFunction,
    kind: DeviceType,
) -> Result<SplitTransport, &'static str> {
    use pci::virtio::{self, COMMON_CFG_BYTES, CapError};
    let address = pci::PciAddress::new(0, at.bus, at.device, at.function);
    let layout = virtio::layout(access, address, |bar| memory_bar(root, access, at, bar)).map_err(
        |error| match error {
            CapError::Loops => "its capability list loops",
            CapError::TooHigh(_) => "a virtio capability runs past the configuration header",
            CapError::NoBar(_) => "a virtio structure is not in a memory BAR",
            CapError::OutsideBar(_) => "a virtio structure lies outside its BAR",
            CapError::Missing(_) => "a virtio structure is missing",
            CapError::TooLarge(_) => "a virtio structure is larger than any device needs",
        },
    )?;
    // virtio-drivers maps each, and panics on one past what the CPU addresses.
    if !layout
        .regions
        .iter()
        .all(|r| memory::addressable(r.phys, r.len))
    {
        return Err("a virtio structure lies past what the CPU can address");
    }
    let common = memory::map_physical(layout.common.phys, COMMON_CFG_BYTES, DEVICE)?;
    let len = layout.notify.len.min(NOTIFY_MAP_BYTES);
    let notify = Notify {
        base: memory::map_physical(layout.notify.phys, len, DEVICE)?,
        len,
        multiplier: layout.multiplier,
    };
    let inner =
        PciTransport::new::<KernelHal, _>(root, at).map_err(|_| "transport setup failed")?;
    let mut transport = SplitTransport::new(inner, common, notify, *access, at);
    // The net and GPU drivers set up two queues, blk and rng one.
    let queues = match kind {
        DeviceType::Network | DeviceType::GPU => 2,
        _ => 1,
    };
    if !transport.notify_offsets_fit(queues) {
        return Err("a queue's notify offset lies past the mapped part of its notify region");
    }
    // Under `iommu=on`, confined before any queue is set up, or refused
    // (and reset as it drops).
    transport.admit()
}

/// Gives the function's first MSI-X entry a vector of its own, delivered to the
/// boot CPU, and turns MSI-X on with legacy INTx off. The device then raises
/// that vector, and `handler` runs for it.
fn enable_msix(
    root: &mut PciRoot<EcamAccess>,
    access: &EcamAccess,
    function: DeviceFunction,
    handler: crate::irq::Handler,
) -> Result<u8, &'static str> {
    use pci::msix::{self, ENTRY_BYTES};
    let address = pci::PciAddress::new(0, function.bus, function.device, function.function);
    let msix = msix::msix(access, address).ok_or("no MSI-X")?;
    let (base, size) = memory_bar(root, access, function, msix.table_bar)
        .ok_or("its MSI-X table is not in a memory BAR")?;
    // The table's offset is the device's to give: keep it inside the BAR.
    let entry = pci::bar_range(base, size, u64::from(msix.table_offset), ENTRY_BYTES)
        .ok_or("its MSI-X table lies outside its BAR")?;
    let table = memory::map_physical(entry, ENTRY_BYTES, DEVICE)?;
    let boot_apic = crate::percpu::get(0)
        .lapic_id
        .load(core::sync::atomic::Ordering::Relaxed);
    // The message's destination is 8 bits (no interrupt remapping), and 255 is
    // broadcast, as for the I/O APIC (#1637's review).
    let boot_apic = u8::try_from(boot_apic)
        .ok()
        .filter(|&id| id != 0xff)
        .ok_or("its MSI-X message cannot reach a boot APIC ID above 254")?;
    let vector = crate::irq::allocate(handler).ok_or("no free interrupt vector")?;
    let (message, data) = msix::message(boot_apic, vector);
    let words = [message as u32, (message >> 32) as u32, data, 0];
    for (i, word) in words.into_iter().enumerate() {
        // SAFETY: `table` maps the first entry of the table uncached; the last
        // word clears its mask bit.
        unsafe { (table as *mut u32).add(i).write_volatile(word) };
    }
    // Command register bit 10: no legacy INTx while MSI-X is on. The status half
    // is written as zeros, which leaves its write-1-to-clear bits alone.
    // SAFETY: offset 0x04 of this function's configuration space.
    unsafe {
        use pci::ConfigRegionAccess;
        let command = access.read(address, 0x04) & 0xFFFF;
        access.write(address, 0x04, command | 1 << 10);
    }
    msix.enable(access, address, true);
    Ok(vector)
}

/// Gives the function's one MSI vector a vector of its own, delivered to the
/// boot CPU, and turns MSI on with legacy INTx off, for a device with MSI and
/// no MSI-X (HD Audio controllers may have only that).
fn enable_msi(
    access: &EcamAccess,
    function: DeviceFunction,
    handler: crate::irq::Handler,
) -> Result<u8, &'static str> {
    use pci::msix;
    let address = pci::PciAddress::new(0, function.bus, function.device, function.function);
    let msi = msix::msi(access, address).ok_or("no MSI")?;
    let vector = crate::irq::allocate(handler).ok_or("no free interrupt vector")?;
    let boot_apic = crate::percpu::get(0)
        .lapic_id
        .load(core::sync::atomic::Ordering::Relaxed);
    // Command register bit 10: no legacy INTx. The status half is written as
    // zeros, which leaves its write-1-to-clear bits alone.
    // SAFETY: offset 0x04 of this function's configuration space.
    unsafe {
        use pci::ConfigRegionAccess;
        let command = access.read(address, 0x04) & 0xFFFF;
        access.write(address, 0x04, command | 1 << 10);
    }
    msi.enable(access, address, msix::message(boot_apic as u8, vector));
    Ok(vector)
}

/// BAR0 of a function being bound (an NVMe or xHCI controller, the
/// watchdog), with memory decoding turned on, and bus mastering too for one
/// that does DMA (`dma`).
fn memory_bar0(
    root: &mut PciRoot<EcamAccess>,
    access: &EcamAccess,
    function: DeviceFunction,
    dma: bool,
) -> Result<(u64, u64), &'static str> {
    let (_, command) = root.get_status_command(function);
    // Sizing a BAR rewrites it: keep decoding off meanwhile.
    root.set_command(function, command - Command::MEMORY_SPACE);
    let bar = memory_bar(root, access, function, 0);
    let master = if dma {
        Command::BUS_MASTER
    } else {
        Command::empty()
    };
    root.set_command(function, command | Command::MEMORY_SPACE | master);
    bar.ok_or("BAR0 is not an assigned memory BAR")
}

/// Memory BAR `index` (0-5) of `function`: its address and size, as firmware
/// assigned them. Sizing rewrites the BAR (`bar_info` turns decoding off
/// meanwhile), so this is only for a function being bound, before its driver
/// starts. A 64-bit BAR at 5, or the upper half of a 64-bit one, is refused
/// before `bar_info`, which would leave it all-ones and decoding off (H7-5).
fn memory_bar(
    root: &mut PciRoot<EcamAccess>,
    access: &EcamAccess,
    function: DeviceFunction,
    index: u8,
) -> Option<(u64, u64)> {
    let bars = core::array::from_fn(|i| access.read_word(function, 0x10 + 4 * i as u8));
    if !pci::sizable_bar(&bars, index) {
        return None;
    }
    match root.bar_info(function, index) {
        Ok(Some(BarInfo::Memory { address, size, .. })) if address != 0 && size != 0 => {
            Some((address, size))
        }
        _ => None,
    }
}
