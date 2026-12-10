//! The PCI Express capability (ID 0x10; PCIe Base 6.0, 7.5.3), which the
//! capability walk finds: what kind of port or device the function is, its
//! payload and read request sizes and whether it can reset itself (FLR), its
//! link (speed 2.5 to 64 GT/s, width x1 to x32, training, data link layer
//! active), its slot (hot-plug, the power indicator), and, from version 2,
//! the second set of registers. [`Link`] shows the link as the kernel logs
//! it: "x4 at 8 GT/s of x4 at 16 GT/s".
//!
//! [`decode`] is pure, over the capability's bytes from its header on. What
//! the device says is checked, not trusted: a capability shorter than its
//! version and kind of function need is refused, and no register the kind
//! does not have is read; a speed or width code the spec does not give is
//! kept as unknown; a link that says it runs past what it can do is flagged,
//! and one counts as degraded only while it is up and all four of its speed
//! and width codes are known; a reserved port type is kept as its number.
//! [`read`] refuses an offset at or past 0x100.

use crate::msix::CONFIG_END;
use crate::{ConfigRegionAccess, PciAddress};
use core::fmt;

/// The PCI Express capability's ID.
pub const CAP_PCIE: u8 = 0x10;
/// Bytes of the whole version 1 structure (through Root Status), and of the
/// version 2 one (through Slot Status 2). A kind of function needs only as
/// far as its last register: see [`decode`].
pub const V1_BYTES: usize = 0x24;
pub const V2_BYTES: usize = 0x3C;
/// Where each set of registers ends: the device ones (every function), the
/// link ones (a function with a link), the slot ones (a port with a slot);
/// the root ones (a root port or event collector) end at [`V1_BYTES`]. From
/// version 2, the second device and link ones; the second slot ones end at
/// [`V2_BYTES`].
const DEVICE_END: usize = 0x0C;
const LINK_END: usize = 0x14;
const SLOT_END: usize = 0x1C;
const DEVICE2_END: usize = 0x2C;
const LINK2_END: usize = 0x34;

/// What kind of function it is (PCI Express Capabilities bits 7:4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortType {
    Endpoint,
    LegacyEndpoint,
    RootPort,
    UpstreamSwitch,
    DownstreamSwitch,
    PcieToPciBridge,
    PciToPcieBridge,
    RootComplexEndpoint,
    RootComplexEventCollector,
    /// A value the spec reserves.
    Reserved(u8),
}

impl PortType {
    fn from(code: u8) -> Self {
        match code {
            0 => PortType::Endpoint,
            1 => PortType::LegacyEndpoint,
            4 => PortType::RootPort,
            5 => PortType::UpstreamSwitch,
            6 => PortType::DownstreamSwitch,
            7 => PortType::PcieToPciBridge,
            8 => PortType::PciToPcieBridge,
            9 => PortType::RootComplexEndpoint,
            10 => PortType::RootComplexEventCollector,
            other => PortType::Reserved(other),
        }
    }

    /// Whether it has a link of its own: not one integrated in the root
    /// complex.
    pub fn has_link(self) -> bool {
        !matches!(
            self,
            PortType::RootComplexEndpoint | PortType::RootComplexEventCollector
        )
    }

    /// Whether a slot may sit below it: a root port or a switch's
    /// downstream port.
    pub fn has_slot(self) -> bool {
        matches!(self, PortType::RootPort | PortType::DownstreamSwitch)
    }

    /// Whether it has the root registers: a root port or event collector.
    fn has_root(self) -> bool {
        matches!(
            self,
            PortType::RootPort | PortType::RootComplexEventCollector
        )
    }

    /// The bytes a version-`version` capability of this kind needs: through
    /// its last register, with the slot ones where `slot` (the slot bit, on a
    /// port that may have one). A reserved type needs the whole structure.
    fn need(self, version: u8, slot: bool) -> usize {
        match (version, self) {
            (1, PortType::Reserved(_)) => V1_BYTES,
            (_, PortType::Reserved(_)) => V2_BYTES,
            (1, _) if self.has_root() => V1_BYTES,
            (1, _) if slot => SLOT_END,
            (1, _) if self.has_link() => LINK_END,
            (1, _) => DEVICE_END,
            _ if slot => V2_BYTES,
            _ if self.has_link() => LINK2_END,
            _ => DEVICE2_END,
        }
    }
}

/// A link speed code (1 to 6 for 2.5 to 64 GT/s).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Speed(pub u8);

impl Speed {
    /// The speed in tenths of GT/s, or None for a code the spec does not give.
    pub fn tenths(self) -> Option<u16> {
        match self.0 {
            1 => Some(25),
            2 => Some(50),
            3 => Some(80),
            4 => Some(160),
            5 => Some(320),
            6 => Some(640),
            _ => None,
        }
    }
}

impl fmt::Display for Speed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.tenths() {
            Some(t) if t % 10 == 0 => write!(f, "{} GT/s", t / 10),
            Some(t) => write!(f, "{}.{} GT/s", t / 10, t % 10),
            None => write!(f, "speed code {}", self.0),
        }
    }
}

/// A link width (lanes): x1, x2, x4, x8, x12, x16 and x32 are the widths
/// the spec encodes, and any other value is not one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Width(pub u8);

impl Width {
    pub fn valid(self) -> bool {
        matches!(self.0, 1 | 2 | 4 | 8 | 12 | 16 | 32)
    }
}

impl fmt::Display for Width {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.valid() {
            true => write!(f, "x{}", self.0),
            false => write!(f, "width code {}", self.0),
        }
    }
}

/// Device Capabilities and Control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Device {
    /// The largest payload it takes, and the one set, in bytes; None for a
    /// reserved code.
    pub max_payload_supported: Option<u16>,
    pub max_payload: Option<u16>,
    pub max_read_request: Option<u16>,
    /// Function Level Reset: it can reset itself alone.
    pub flr: bool,
}

/// Link Capabilities and Status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link {
    /// The fastest it can go: from version 2, the fastest speed in the
    /// Supported Link Speeds Vector where that is given, as the spec advises
    /// software to use and Linux does; otherwise Max Link Speed.
    pub max_speed: Speed,
    pub max_width: Width,
    pub speed: Speed,
    pub width: Width,
    /// The link is training.
    pub training: bool,
    /// The data link layer is active, where the port reports it.
    pub dll_active: bool,
    pub dll_reporting: bool,
    pub port_number: u8,
}

impl Link {
    /// The status says faster or wider than the capability allows.
    pub fn over_capability(&self) -> bool {
        let known = |s: Speed| s.tenths().is_some();
        let faster = known(self.speed) && known(self.max_speed) && self.speed > self.max_speed;
        let wider = self.width.valid() && self.max_width.valid() && self.width > self.max_width;
        faster || wider
    }

    /// Up, and running slower or narrower than it can; never while any of
    /// its four speed and width codes is one the spec does not give, in
    /// either dimension: a link that is down may still read a speed.
    pub fn degraded(&self) -> bool {
        let known = self.speed.tenths().is_some()
            && self.max_speed.tenths().is_some()
            && self.max_width.valid();
        // up() checks the fourth, the width it runs at.
        known && self.up() && (self.speed < self.max_speed || self.width < self.max_width)
    }

    /// Not training, at a width the spec gives (a link that is down reads
    /// width 0), and its data link layer active where it reports that.
    fn up(&self) -> bool {
        !self.training && self.width.valid() && (self.dll_active || !self.dll_reporting)
    }
}

impl fmt::Display for Link {
    /// "x4 at 8 GT/s of x4 at 16 GT/s", with what is wrong after it.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} at {} of {} at {}",
            self.width, self.speed, self.max_width, self.max_speed
        )?;
        if self.training {
            f.write_str(", training")?;
        }
        if self.over_capability() {
            f.write_str(", past its capability")?;
        }
        Ok(())
    }
}

/// Slot Capabilities.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    pub attention_button: bool,
    pub power_controller: bool,
    pub mrl_sensor: bool,
    pub attention_indicator: bool,
    pub power_indicator: bool,
    pub hot_plug_surprise: bool,
    pub hot_plug: bool,
    /// The physical slot number.
    pub number: u16,
}

/// The version 2 registers, as given. The link ones are 0 for a function
/// with no link, and Slot Capabilities 2 is 0 unless it has a slot: they are
/// not its registers, and the spec has them read as 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Two {
    pub device_capabilities: u32,
    pub device_control: u16,
    /// Supported Link Speeds Vector (Link Capabilities 2 bits 7:1): bit n
    /// set for speed code n.
    pub supported_speeds: u8,
    /// Target Link Speed (Link Control 2 bits 3:0).
    pub target_speed: Speed,
    pub link_status: u16,
    pub slot_capabilities: u32,
}

impl Two {
    /// Whether speed code `speed` is among the supported ones.
    pub fn supports(&self, speed: Speed) -> bool {
        (1..=7).contains(&speed.0) && self.supported_speeds & (1 << speed.0) != 0
    }

    /// The fastest supported speed; None for an empty vector (from before
    /// PCIe 3.0, or no link). Bit 0 is reserved, and never a speed.
    pub fn max_speed(&self) -> Option<Speed> {
        let vector = self.supported_speeds & 0xFE;
        (vector != 0).then(|| Speed(7 - vector.leading_zeros() as u8))
    }
}

/// The PCI Express capability, decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pcie {
    /// 1 or 2 (a later version is read as 2).
    pub version: u8,
    pub port: PortType,
    pub interrupt_message: u8,
    pub device: Device,
    /// None for a function integrated in the root complex.
    pub link: Option<Link>,
    /// Some only where the slot bit is set on a root or downstream port.
    pub slot: Option<Slot>,
    /// None for version 1.
    pub two: Option<Two>,
}

/// Why the capability was not decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PcieError {
    /// The capability's ID is not 0x10.
    NotPcie(u8),
    /// Version 0: no version the spec gives.
    BadVersion(u8),
    /// Fewer bytes than its version and kind of function need.
    Short { have: usize, need: usize },
    /// An offset at or past 0x100, outside conventional configuration space.
    BadOffset(u16),
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// 128 << code bytes, for codes 0 to 5 (128 B to 4 KiB).
fn size(code: u32) -> Option<u16> {
    (code <= 5).then(|| 128 << code)
}

/// Decodes the capability whose bytes, from its header on, are `bytes`.
pub fn decode(bytes: &[u8]) -> Result<Pcie, PcieError> {
    let id = *bytes.first().ok_or(PcieError::Short { have: 0, need: 4 })?;
    if id != CAP_PCIE {
        return Err(PcieError::NotPcie(id));
    }
    if bytes.len() < 4 {
        return Err(PcieError::Short {
            have: bytes.len(),
            need: 4,
        });
    }
    let caps = u16_at(bytes, 2);
    let version = (caps & 0xF) as u8;
    if version == 0 {
        return Err(PcieError::BadVersion(0));
    }
    let port = PortType::from(((caps >> 4) & 0xF) as u8);
    let slot_implemented = caps & (1 << 8) != 0 && port.has_slot();
    let need = port.need(version, slot_implemented);
    if bytes.len() < need {
        return Err(PcieError::Short {
            have: bytes.len(),
            need,
        });
    }
    let device_caps = u32_at(bytes, 0x04);
    let control = u32::from(u16_at(bytes, 0x08));
    let device = Device {
        max_payload_supported: size(device_caps & 0x7),
        max_payload: size((control >> 5) & 0x7),
        max_read_request: size((control >> 12) & 0x7),
        flr: device_caps & (1 << 28) != 0,
    };
    let mut link = port.has_link().then(|| {
        let caps = u32_at(bytes, 0x0C);
        let status = u16_at(bytes, 0x12);
        Link {
            max_speed: Speed((caps & 0xF) as u8),
            max_width: Width(((caps >> 4) & 0x3F) as u8),
            speed: Speed((status & 0xF) as u8),
            width: Width(((status >> 4) & 0x3F) as u8),
            training: status & (1 << 11) != 0,
            dll_active: status & (1 << 13) != 0,
            dll_reporting: caps & (1 << 20) != 0,
            port_number: (caps >> 24) as u8,
        }
    });
    let slot = slot_implemented.then(|| {
        let caps = u32_at(bytes, 0x14);
        let bit = |n: u32| caps & (1 << n) != 0;
        Slot {
            attention_button: bit(0),
            power_controller: bit(1),
            mrl_sensor: bit(2),
            attention_indicator: bit(3),
            power_indicator: bit(4),
            hot_plug_surprise: bit(5),
            hot_plug: bit(6),
            number: (caps >> 19) as u16,
        }
    });
    let two = (version >= 2).then(|| {
        // The second link and slot registers only where it has them.
        let link2 = |at| match link.is_some() {
            true => u32_at(bytes, at),
            false => 0,
        };
        Two {
            device_capabilities: u32_at(bytes, 0x24),
            device_control: u16_at(bytes, 0x28),
            supported_speeds: (link2(0x2C) & 0xFE) as u8,
            target_speed: Speed((link2(0x30) & 0xF) as u8),
            link_status: (link2(0x30) >> 16) as u16,
            slot_capabilities: match slot_implemented {
                true => u32_at(bytes, 0x34),
                false => 0,
            },
        }
    });
    if let (Some(link), Some(fastest)) = (&mut link, two.and_then(|t| t.max_speed())) {
        link.max_speed = fastest;
    }
    Ok(Pcie {
        version: version.min(2),
        port,
        interrupt_message: ((caps >> 9) & 0x1F) as u8,
        device,
        link,
        slot,
        two,
    })
}

/// Reads and decodes the capability at `offset` of the function's
/// configuration space: as many of its bytes as lie below 0x100, at most
/// [`V2_BYTES`]. An offset at or past 0x100 is refused, with nothing read.
pub fn read(
    access: &impl ConfigRegionAccess,
    address: PciAddress,
    offset: u16,
) -> Result<Pcie, PcieError> {
    if offset >= CONFIG_END {
        return Err(PcieError::BadOffset(offset));
    }
    let mut bytes = [0u8; V2_BYTES];
    let start = offset & 0xFC;
    let len = usize::from(CONFIG_END.saturating_sub(start)).min(V2_BYTES);
    for at in (0..len).step_by(4) {
        // SAFETY: the caller's access covers this function's configuration
        // space; every offset here is below 0x100.
        let dword = unsafe { access.read(address, start + at as u16) };
        bytes[at..at + 4].copy_from_slice(&dword.to_le_bytes());
    }
    decode(&bytes[..len])
}
