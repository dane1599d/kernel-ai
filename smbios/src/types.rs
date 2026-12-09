//! Typed views of the structures that say what the machine is. Each `parse`
//! takes a structure of its type, refuses one shorter than the type's first
//! version ([`Error::ShortStructure`]), and reads later fields only when the
//! structure is long enough to have them (`None` otherwise). Every string is
//! resolved at parse, so a string index past its set is
//! [`Error::BadStringIndex`] there and nowhere later.

use crate::{Error, Structure, Text};

pub const BIOS: u8 = 0;
pub const SYSTEM: u8 = 1;
pub const BASEBOARD: u8 = 2;
pub const PROCESSOR: u8 = 4;
pub const SLOT: u8 = 9;
pub const MEMORY_DEVICE: u8 = 17;
pub const ONBOARD_DEVICE: u8 = 41;

fn kind(structure: &Structure<'_>, want: u8, length: usize) -> Result<(), Error> {
    if structure.kind != want {
        return Err(Error::WrongType {
            want,
            kind: structure.kind,
        });
    }
    structure.needs(length)
}

/// Type 0: the firmware.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bios<'a> {
    pub vendor: Text<'a>,
    pub version: Text<'a>,
    pub release_date: Text<'a>,
    /// The ROM size in KiB: 64 KiB times (byte + 1); when the byte is 0xFF,
    /// the extended size (3.1), or 16 MiB in a structure too short to have
    /// it. `None` for reserved units or an extended size of 0.
    pub rom_kib: Option<u64>,
    /// The system BIOS major and minor release (2.4); `None` when both are
    /// 0xFF (not given).
    pub release: Option<(u8, u8)>,
}

impl<'a> Bios<'a> {
    pub fn parse(s: &Structure<'a>) -> Result<Self, Error> {
        kind(s, BIOS, 0x12)?;
        let rom_kib = match (s.byte(0x09), s.word(0x18)) {
            (Some(0xFF), Some(extended)) => {
                let size = u64::from(extended & 0x3FFF);
                match extended >> 14 {
                    _ if size == 0 => None,
                    0 => Some(size * 1024),
                    1 => Some(size * 1024 * 1024),
                    // Units 10b and 11b are reserved.
                    _ => None,
                }
            }
            (Some(0xFF), None) => Some(16 * 1024),
            (Some(blocks), _) => Some((u64::from(blocks) + 1) * 64),
            (None, _) => None,
        };
        Ok(Bios {
            vendor: s.string_at(0x04)?,
            version: s.string_at(0x05)?,
            release_date: s.string_at(0x08)?,
            rom_kib,
            release: s
                .byte(0x14)
                .zip(s.byte(0x15))
                .filter(|&release| release != (0xFF, 0xFF)),
        })
    }
}

/// Type 1: the system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct System<'a> {
    pub manufacturer: Text<'a>,
    pub product: Text<'a>,
    pub version: Text<'a>,
    pub serial: Text<'a>,
    /// The UUID's 16 bytes as stored (2.1).
    pub uuid: Option<[u8; 16]>,
    pub sku: Text<'a>,
    pub family: Text<'a>,
}

impl<'a> System<'a> {
    pub fn parse(s: &Structure<'a>) -> Result<Self, Error> {
        kind(s, SYSTEM, 0x08)?;
        Ok(System {
            manufacturer: s.string_at(0x04)?,
            product: s.string_at(0x05)?,
            version: s.string_at(0x06)?,
            serial: s.string_at(0x07)?,
            uuid: s.formatted.get(0x08..0x18).and_then(|b| b.try_into().ok()),
            sku: s.string_at(0x19)?,
            family: s.string_at(0x1A)?,
        })
    }
}

/// Type 2: the baseboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Baseboard<'a> {
    pub manufacturer: Text<'a>,
    pub product: Text<'a>,
    pub version: Text<'a>,
    pub serial: Text<'a>,
    pub asset_tag: Text<'a>,
    /// The board type (0x0A is a motherboard).
    pub board_type: Option<u8>,
}

impl<'a> Baseboard<'a> {
    pub fn parse(s: &Structure<'a>) -> Result<Self, Error> {
        kind(s, BASEBOARD, 0x08)?;
        Ok(Baseboard {
            manufacturer: s.string_at(0x04)?,
            product: s.string_at(0x05)?,
            version: s.string_at(0x06)?,
            serial: s.string_at(0x07)?,
            asset_tag: s.string_at(0x08)?,
            board_type: s.byte(0x0D),
        })
    }
}

/// Type 4: a processor socket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Processor<'a> {
    pub socket: Text<'a>,
    pub manufacturer: Text<'a>,
    pub version: Text<'a>,
    /// The CPUID signature and feature flags as stored.
    pub id: u64,
    /// `None` when 0 (unknown).
    pub max_mhz: Option<u16>,
    pub current_mhz: Option<u16>,
    /// Bit 6: the socket is populated.
    pub status: Option<u8>,
    /// Cores and threads (2.5), from the 3.0 words when the byte says 0xFF;
    /// `None` when 0 (unknown).
    pub cores: Option<u16>,
    pub threads: Option<u16>,
}

impl<'a> Processor<'a> {
    pub fn parse(s: &Structure<'a>) -> Result<Self, Error> {
        kind(s, PROCESSOR, 0x1A)?;
        let count = |byte: usize, word: usize| {
            match s.byte(byte) {
                Some(0xFF) => s.word(word),
                other => other.map(u16::from),
            }
            .filter(|&n| n != 0)
        };
        let known = |mhz: Option<u16>| mhz.filter(|&mhz| mhz != 0);
        Ok(Processor {
            socket: s.string_at(0x04)?,
            manufacturer: s.string_at(0x07)?,
            version: s.string_at(0x10)?,
            id: s.qword(0x08).unwrap_or(0),
            max_mhz: known(s.word(0x14)),
            current_mhz: known(s.word(0x16)),
            status: s.byte(0x18),
            cores: count(0x23, 0x2A),
            threads: count(0x25, 0x2E),
        })
    }

    pub fn populated(&self) -> bool {
        self.status.is_some_and(|status| status & 0x40 != 0)
    }
}

/// Where a PCI function is: segment, bus, device and function.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PciAddress {
    pub segment: u16,
    pub bus: u8,
    pub device: u8,
    pub function: u8,
}

fn pci(s: &Structure<'_>, at: usize) -> Option<PciAddress> {
    let (segment, bus, devfn) = (s.word(at)?, s.byte(at + 2)?, s.byte(at + 3)?);
    // Bus and device/function all ones: the firmware does not say, whatever
    // the segment.
    if bus == 0xFF && devfn == 0xFF {
        return None;
    }
    Some(PciAddress {
        segment,
        bus,
        device: devfn >> 3,
        function: devfn & 0x7,
    })
}

/// Type 9: a slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot<'a> {
    pub designation: Text<'a>,
    /// The slot type: PCI Express kinds are 0xA5 onwards, and several
    /// below it too (0x1F to 0x24 and others in 3.x).
    pub slot_type: u8,
    pub bus_width: u8,
    /// Current usage: 3 available, 4 in use, 5 unavailable.
    pub usage: u8,
    pub length: u8,
    pub id: u16,
    /// Where the slot's device is (2.6).
    pub address: Option<PciAddress>,
}

impl<'a> Slot<'a> {
    pub fn parse(s: &Structure<'a>) -> Result<Self, Error> {
        kind(s, SLOT, 0x0C)?;
        Ok(Slot {
            designation: s.string_at(0x04)?,
            slot_type: s.byte(0x05).unwrap_or(0),
            bus_width: s.byte(0x06).unwrap_or(0),
            usage: s.byte(0x07).unwrap_or(0),
            length: s.byte(0x08).unwrap_or(0),
            id: s.word(0x09).unwrap_or(0),
            address: pci(s, 0x0D),
        })
    }

    pub fn in_use(&self) -> bool {
        self.usage == 4
    }

    pub fn available(&self) -> bool {
        self.usage == 3
    }
}

/// Type 17: a memory device (a DIMM slot).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryDevice<'a> {
    pub locator: Text<'a>,
    pub bank: Text<'a>,
    /// The size in MiB; `Some(0)` for an empty slot, `None` when unknown.
    pub size_mib: Option<u64>,
    pub form_factor: u8,
    pub memory_type: u8,
    /// MT/s (2.3); the extended speed (3.3) when the word is 0xFFFF; `None`
    /// when 0 (unknown).
    pub speed: Option<u32>,
    pub manufacturer: Text<'a>,
    pub serial: Text<'a>,
    pub part_number: Text<'a>,
}

impl<'a> MemoryDevice<'a> {
    pub fn parse(s: &Structure<'a>) -> Result<Self, Error> {
        kind(s, MEMORY_DEVICE, 0x15)?;
        let size_mib = match s.word(0x0C) {
            Some(0xFFFF) | None => None,
            // The extended size (2.7) holds sizes of 32 GiB and up, in MiB.
            Some(0x7FFF) => s.dword(0x1C).map(|mib| u64::from(mib & 0x7FFF_FFFF)),
            // Bit 15: the size is in KiB.
            Some(size) if size & 0x8000 != 0 => Some(u64::from(size & 0x7FFF).div_ceil(1024)),
            Some(size) => Some(u64::from(size)),
        };
        Ok(MemoryDevice {
            locator: s.string_at(0x10)?,
            bank: s.string_at(0x11)?,
            size_mib,
            form_factor: s.byte(0x0E).unwrap_or(0),
            memory_type: s.byte(0x12).unwrap_or(0),
            speed: match s.word(0x15) {
                Some(0xFFFF) => s.dword(0x54),
                other => other.map(u32::from),
            }
            .filter(|&speed| speed != 0),
            manufacturer: s.string_at(0x17)?,
            serial: s.string_at(0x18)?,
            part_number: s.string_at(0x1A)?,
        })
    }
}

/// Type 41: an onboard device, with where it is on PCI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OnboardDevice<'a> {
    pub designation: Text<'a>,
    /// The device type: 03h video, 05h Ethernet, 07h sound, 08h PATA, 09h
    /// SATA, 0Ah SAS, 0Bh wireless LAN, 0Fh NVMe, and so on.
    pub device_type: u8,
    pub enabled: bool,
    pub instance: u8,
    pub address: Option<PciAddress>,
}

impl<'a> OnboardDevice<'a> {
    pub fn parse(s: &Structure<'a>) -> Result<Self, Error> {
        kind(s, ONBOARD_DEVICE, 0x0B)?;
        let kind_byte = s.byte(0x05).unwrap_or(0);
        Ok(OnboardDevice {
            designation: s.string_at(0x04)?,
            device_type: kind_byte & 0x7F,
            enabled: kind_byte & 0x80 != 0,
            instance: s.byte(0x06).unwrap_or(0),
            address: pci(s, 0x07),
        })
    }
}
