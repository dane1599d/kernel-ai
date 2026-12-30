//! The virtio structures a function's capabilities point at (VirtIO 1.2,
//! 4.1.4), checked before virtio-drivers 0.13's `PciTransport::new` reads them
//! (bug hunt 7, H7-1 to H7-4). That crate is pinned and trusts the device: it
//! walks the capability list with no hop count, adds a capability's offset and
//! length in u32 and its field offsets in u8, indexes its notify region with
//! an unwrap, and waits for a reset with no bound. [`layout`] walks the list
//! as it would, and refuses a list or a capability it could not take safely:
//! a list that comes back to a capability already read (where the kernel's
//! other walks, `msix::capabilities`, cut off after 48 hops, this one refuses
//! the function, since virtio-drivers' own walk comes after it and has no
//! bound), a vendor capability placed too high, and a structure outside its
//! BAR or larger than a device needs;
//! [`notify_index`] and [`reset_settled`] are the checked notify and the
//! bounded reset the kernel's transport uses in place of its own, and
//! [`bus_master_off`] and [`clears_bus_master`] turn a dropped or refused
//! function's bus mastering off, read back, and say when.

use crate::{ConfigRegionAccess, PciAddress};
use alloc::vec::Vec;

/// Vendor-specific capability, which virtio's structures are.
pub const CAP_VENDOR: u8 = 0x09;
/// `cfg_type`s virtio-drivers maps: common, notify, ISR and device
/// configuration (VirtIO 1.2, 4.1.4).
pub const COMMON_CFG: u8 = 1;
pub const NOTIFY_CFG: u8 = 2;
pub const ISR_CFG: u8 = 3;
pub const DEVICE_CFG: u8 = 4;
/// Bytes of the common configuration structure a driver uses.
pub const COMMON_CFG_BYTES: u64 = 56;
/// The furthest a vendor capability may start: virtio-drivers reads up to its
/// notify multiplier, the dword at +16, adding to a u8 offset, so a notify
/// capability past this would wrap. It is deliberately conservative: every
/// vendor capability is held to it, though one at 0xF0 that virtio-drivers
/// reads only to +12 would not wrap.
pub const LAST_CAP_OFFSET: u16 = 0xEC;
/// The largest notify region taken: QEMU's page per queue for 1024 queues.
/// virtio-drivers maps every structure whole, so a length near 4 GiB in a
/// large BAR would otherwise map gigabytes.
pub const MAX_NOTIFY_BYTES: u64 = 4 << 20;
/// The largest common, ISR or device configuration taken; QEMU's are a page.
pub const MAX_STRUCTURE_BYTES: u64 = 64 << 10;
/// Status register bit: the function has a capability list.
const STATUS_CAPABILITIES: u32 = 1 << 20;
const CAPABILITY_POINTER: u16 = 0x34;
/// virtio-drivers skips a vendor capability shorter than this, and takes a
/// notify capability only from [`NOTIFY_CAP_LEN`] up.
const CAP_LEN: u8 = 16;
const NOTIFY_CAP_LEN: u8 = 20;

/// A structure's place in physical memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub phys: u64,
    pub len: u64,
}

/// Where a function's virtio structures are, every one inside its BAR.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    pub common: Region,
    pub notify: Region,
    /// `notify_off_multiplier`: a queue's notify address is its
    /// `queue_notify_off` times this, into [`Layout::notify`].
    pub multiplier: u32,
    /// Every region virtio-drivers maps: these two, the ISR and the device's
    /// configuration if it has one.
    pub regions: Vec<Region>,
}

/// Why a function's capabilities were refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapError {
    /// The list comes back to a capability already read (H7-1).
    Loops,
    /// A vendor capability at this offset, too high for its fields (H7-2).
    TooHigh(u16),
    /// A structure in BAR `n`, which is not a memory BAR it can be sized in.
    NoBar(u8),
    /// A structure that runs past its BAR, or whose offset and length wrap
    /// u32 (H7-2).
    OutsideBar(u8),
    /// No structure of this `cfg_type`, or one too short for its fields.
    Missing(u8),
    /// A structure of this `cfg_type` longer than [`MAX_NOTIFY_BYTES`] or
    /// [`MAX_STRUCTURE_BYTES`].
    TooLarge(u8),
}

fn read(access: &impl ConfigRegionAccess, address: PciAddress, offset: u16) -> u32 {
    // SAFETY: the caller's access covers this function's configuration space;
    // offsets here stay inside its first 256 bytes.
    unsafe { access.read(address, offset) }
}

/// The capabilities as virtio-drivers' `CapabilityIterator` reads them, as
/// (ID, offset, header dword): from the pointer at 0x34 masked with 0xFC,
/// until a next of 0, below 0x40 or unaligned. That iterator has no bound; a
/// list that comes back to an offset already read loops it for good, and is
/// refused here.
fn capabilities(
    access: &impl ConfigRegionAccess,
    address: PciAddress,
) -> Result<Vec<(u8, u16, u32)>, CapError> {
    let mut found = Vec::new();
    if read(access, address, 0x04) & STATUS_CAPABILITIES == 0 {
        return Ok(found);
    }
    let mut seen = [false; 64];
    let mut at = (read(access, address, CAPABILITY_POINTER) & 0xFC) as u16;
    loop {
        let slot = &mut seen[usize::from(at / 4)];
        if *slot {
            return Err(CapError::Loops);
        }
        *slot = true;
        let header = read(access, address, at);
        found.push((header as u8, at, header));
        let next = (header >> 8) as u8;
        if next == 0 || next < 0x40 || next & 3 != 0 {
            return Ok(found);
        }
        at = u16::from(next);
    }
}

/// Where `address`'s virtio structures lie, from its capabilities, each
/// checked against its BAR as `bar` reports it (address and size, or `None`
/// for one that is not a memory BAR). The capabilities taken are the ones
/// virtio-drivers takes, the first of each type; any vendor capability placed
/// too high is refused, taken or not.
pub fn layout(
    access: &impl ConfigRegionAccess,
    address: PciAddress,
    mut bar: impl FnMut(u8) -> Option<(u64, u64)>,
) -> Result<Layout, CapError> {
    let mut taken: [Option<(Region, u32)>; 4] = [None; 4];
    for (id, at, header) in capabilities(access, address)? {
        if id != CAP_VENDOR {
            continue;
        }
        if at > LAST_CAP_OFFSET {
            return Err(CapError::TooHigh(at));
        }
        let (cap_len, cfg_type) = ((header >> 16) as u8, (header >> 24) as u8);
        if cap_len < CAP_LEN || !(COMMON_CFG..=DEVICE_CFG).contains(&cfg_type) {
            continue;
        }
        if cfg_type == NOTIFY_CFG && cap_len < NOTIFY_CAP_LEN {
            continue;
        }
        let slot = &mut taken[usize::from(cfg_type - 1)];
        if slot.is_some() {
            continue;
        }
        let index = read(access, address, at + 4) as u8;
        let offset = read(access, address, at + 8);
        let length = read(access, address, at + 12);
        let most = match cfg_type {
            NOTIFY_CFG => MAX_NOTIFY_BYTES,
            _ => MAX_STRUCTURE_BYTES,
        };
        if u64::from(length) > most {
            return Err(CapError::TooLarge(cfg_type));
        }
        let (base, size) = match index {
            0..=5 => bar(index).ok_or(CapError::NoBar(index))?,
            _ => return Err(CapError::NoBar(index)),
        };
        // virtio-drivers adds these in u32 before comparing with the size.
        offset
            .checked_add(length)
            .ok_or(CapError::OutsideBar(index))?;
        let phys = crate::bar_range(base, size, offset.into(), length.into())
            .ok_or(CapError::OutsideBar(index))?;
        let multiplier = match cfg_type {
            NOTIFY_CFG => read(access, address, at + 16),
            _ => 0,
        };
        let region = Region {
            phys,
            len: length.into(),
        };
        *slot = Some((region, multiplier));
    }
    let [common, notify, isr, device] = taken;
    let common = common
        .filter(|(region, _)| region.len >= COMMON_CFG_BYTES)
        .ok_or(CapError::Missing(COMMON_CFG))?
        .0;
    let (notify, multiplier) = notify.ok_or(CapError::Missing(NOTIFY_CFG))?;
    let isr = isr.ok_or(CapError::Missing(ISR_CFG))?.0;
    let mut regions = Vec::from([common, notify, isr]);
    regions.extend(device.map(|(region, _)| region));
    Ok(Layout {
        common,
        notify,
        multiplier,
        regions,
    })
}

/// The byte offset into a notify region `len` bytes long that a queue with
/// `queue_notify_off` `off` is notified at, with the 16-bit write inside it;
/// `None` for one outside it, which virtio-drivers' notify unwraps (H7-3).
pub fn notify_index(off: u16, multiplier: u32, len: u64) -> Option<u64> {
    let at = u64::from(off) * u64::from(multiplier);
    (at.is_multiple_of(2) && at.checked_add(2)? <= len).then_some(at)
}

/// Waits, once the driver has written 0 to `device_status`, for the device to
/// read back 0, until `now` is `timeout` past its first reading; whether it
/// did. virtio-drivers' drop waits with no bound, and a device reading
/// all-ones never reads 0 (H7-4).
pub fn reset_settled(
    mut status: impl FnMut() -> u8,
    mut now: impl FnMut() -> u64,
    timeout: u64,
) -> bool {
    let start = now();
    loop {
        if status() == 0 {
            return true;
        }
        if now().saturating_sub(start) > timeout {
            return false;
        }
        core::hint::spin_loop();
    }
}

/// The command register's Bus Master Enable (bit 2).
pub const BUS_MASTER: u32 = 1 << 2;

/// Whether a virtio transport's drop turns bus mastering off once the
/// reset is waited for: when the reset did not `settle` (H7-4), and always
/// for a `confined` device, whose entry still names the virtio domain,
/// which holds every virtio device's rings: a device dropped there is never
/// driven again, so it must master nothing more.
pub fn clears_bus_master(confined: bool, settled: bool) -> bool {
    confined || !settled
}

/// Turns Bus Master Enable off in the command register, through `read` and
/// `write` of the dword at offset 0x04, and reads it back: whether it reads
/// 0. The status half is written as zeros, which leaves its bits alone (its
/// error bits clear on a 1). The read back also makes a posted ECAM store
/// land before the caller frees what the device could reach.
pub fn bus_master_off(mut read: impl FnMut() -> u32, mut write: impl FnMut(u32)) -> bool {
    let command = read() & 0xFFFF;
    write(command & !BUS_MASTER);
    read() & BUS_MASTER == 0
}

#[cfg(test)]
mod tests;
