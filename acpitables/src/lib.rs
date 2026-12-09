//! Minimal ACPI reader: walks RSDP, then XSDT or RSDT, and extracts what the kernel
//! needs from the MADT (local APIC, I/O APICs, ISA interrupt overrides, CPUs) and the
//! HPET table, and from the FADT the reset register and the 8042 flag ([`fadt`]).
//! [`ivrs`] reads an AMD IOMMU's IVRS table, which [`parse`] keeps in
//! [`Platform::ivrs`] for `amdvi`.
//! No AML. Host-tested against synthetic tables. [`hpet_counter`]
//! reads the HPET's main counter so a device that splits the read never tears it.

#![no_std]

extern crate alloc;

pub mod fadt;
pub mod hpet_counter;
pub mod ivrs;
pub mod pm1;

use alloc::vec::Vec;

/// Reads physical memory. The kernel maps pages on demand; tests use a fake.
/// Tables may name any 64-bit address: `read` returns `None`, never panics, for
/// a range it cannot map (past 2^64 or past the CPU's physical address width).
pub trait PhysMem {
    fn read(&self, phys: u64, len: usize) -> Option<&[u8]>;
}

/// `len` bytes at `phys`: a shorter slice from `mem` is unreadable, never indexed
/// past.
fn read_exact(mem: &impl PhysMem, phys: u64, len: usize) -> Result<&[u8], Error> {
    mem.read(phys, len)
        .filter(|bytes| bytes.len() == len)
        .ok_or(Error::Unreadable)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Unreadable,
    BadRsdp,
    BadChecksum(&'static str),
    NoMadt,
    /// A table's length is more than [`MAX_TABLE_LEN`], which would map that much
    /// physical memory.
    TableTooLong,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IoApic {
    pub id: u8,
    pub address: u64,
    pub gsi_base: u32,
}

/// An ISA IRQ routed to a different global system interrupt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Override {
    pub irq: u8,
    pub gsi: u32,
    /// MPS INTI flags: bits 0-1 polarity, bits 2-3 trigger mode.
    pub flags: u16,
}

/// A PCIe enhanced configuration (ECAM) window from the MCFG table. `base` is the
/// address bus 0 would have even when `start_bus` is higher, so function
/// (bus, device, function), for `start_bus <= bus <= end_bus`, has its 4 KiB
/// configuration space at `base + (bus << 20 | device << 15 | function << 12)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ecam {
    pub base: u64,
    pub segment: u16,
    pub start_bus: u8,
    pub end_bus: u8,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Platform {
    pub local_apic: u64,
    /// APIC IDs of enabled processors.
    pub cpus: Vec<u8>,
    pub io_apics: Vec<IoApic>,
    pub overrides: Vec<Override>,
    /// HPET register block, if the firmware has an HPET table.
    pub hpet: Option<u64>,
    /// PCIe configuration windows, if the firmware has an MCFG table.
    pub ecam: Vec<Ecam>,
    /// The FADT's reset register, if it has one it supports.
    pub reset: Option<fadt::Reset>,
    /// The FADT says the machine has no 8042 keyboard controller.
    pub no_8042: bool,
    /// The FADT says the machine has no CMOS RTC (IAPC_BOOT_ARCH bit 5).
    pub no_cmos_rtc: bool,
    /// The CMOS byte the FADT names as the RTC's century register, when it
    /// names a byte of CMOS RAM (0x0E to 0x7F).
    pub rtc_century: Option<u8>,
    /// The FADT's ACPI PM timer: the reference clock when there is no HPET.
    pub pm_timer: Option<fadt::PmTimer>,
    /// The FADT's fixed power button, or why there is none.
    pub power_button: fadt::Button,
    /// The IVRS, if the firmware has one: the AMD IOMMUs ([`ivrs`]).
    pub ivrs: Option<ivrs::Ivrs>,
    /// Damaged optional tables (FADT, MCFG, IVRS) left out, as if absent, with why; at
    /// most [`MAX_IGNORED`]. ACPICA too only warns about them.
    pub ignored: Vec<(&'static str, Error)>,
    /// The RSDP's OEM ID: who wrote the tables ("VBOX  " for VirtualBox).
    pub oem_id: [u8; 6],
}

/// How an ISA IRQ reaches the I/O APIC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Route {
    pub gsi: u32,
    pub active_low: bool,
    pub level_triggered: bool,
}

impl Platform {
    /// Whether VirtualBox wrote the tables: it can show KVM's CPUID signature
    /// (`--paravirtprovider kvm`, its default for Linux guests) while its TSC
    /// runs slow after power-on (#1628's review).
    pub fn virtualbox(&self) -> bool {
        &self.oem_id == b"VBOX  "
    }

    /// ISA IRQs are edge-triggered and active-high unless the MADT overrides them.
    pub fn isa_route(&self, irq: u8) -> Route {
        match self.overrides.iter().find(|o| o.irq == irq) {
            Some(o) => Route {
                gsi: o.gsi,
                active_low: o.flags & 0b11 == 0b11,
                level_triggered: (o.flags >> 2) & 0b11 == 0b11,
            },
            None => Route {
                gsi: u32::from(irq),
                active_low: false,
                level_triggered: false,
            },
        }
    }

    /// How the SCI on ISA IRQ `sci` (the FADT's SCI_INT) reaches the I/O APIC.
    /// The SCI is level-triggered and active low unless the MADT overrides
    /// it: in an override's flags, 00 ("conforms to the bus") means the
    /// SCI's own level and low (ACPI 6.5 section 5.2.12.5).
    pub fn sci_route(&self, sci: u16) -> Route {
        let found = u8::try_from(sci)
            .ok()
            .and_then(|irq| self.overrides.iter().find(|o| o.irq == irq));
        let Some(o) = found else {
            return Route {
                gsi: u32::from(sci),
                active_low: true,
                level_triggered: true,
            };
        };
        Route {
            gsi: o.gsi,
            active_low: o.flags & 0b11 != 0b01,
            level_triggered: (o.flags >> 2) & 0b11 != 0b01,
        }
    }

    /// Why the SCI may not have `route`'s GSI, if it may not: the 8042's
    /// keyboard or mouse already has it (their IRQs 1 and 12, as routed). An
    /// SCI there would take over their I/O APIC entry.
    pub fn sci_conflict(&self, route: Route) -> Option<&'static str> {
        if self.no_8042 {
            return None;
        }
        if route.gsi == self.isa_route(1).gsi {
            return Some("its GSI is the keyboard's");
        }
        if route.gsi == self.isa_route(12).gsi {
            return Some("its GSI is the mouse's");
        }
        None
    }

    /// The I/O APIC that owns a global system interrupt.
    pub fn io_apic_for(&self, gsi: u32) -> Option<IoApic> {
        self.io_apics
            .iter()
            .filter(|a| a.gsi_base <= gsi)
            .max_by_key(|a| a.gsi_base)
            .copied()
    }
}

pub(crate) const SDT_HEADER_LEN: usize = 36;

/// The longest table read. The MADT of a machine with a thousand CPUs is under
/// 20 KiB; a table's length is a u32, so firmware could otherwise claim 4 GiB.
pub const MAX_TABLE_LEN: usize = 1 << 20;

/// The most damaged tables [`Platform::ignored`] lists.
pub const MAX_IGNORED: usize = 8;

/// The MADT's header, local APIC address and flags, before its entries.
const MADT_ENTRIES: usize = SDT_HEADER_LEN + 8;

pub fn parse(mem: &impl PhysMem, rsdp: u64) -> Result<Platform, Error> {
    let head = read_exact(mem, rsdp, 20)?;
    if &head[..8] != b"RSD PTR " {
        return Err(Error::BadRsdp);
    }
    if !checksum_ok(head) {
        return Err(Error::BadChecksum("RSDP"));
    }
    let revision = head[15];
    let rsdt = u64::from(u32_at(head, 16));
    let (root, entry_size) = if revision >= 2 {
        let full = read_exact(mem, rsdp, 36)?;
        if !checksum_ok(full) {
            return Err(Error::BadChecksum("extended RSDP"));
        }
        (u64_at(full, 24), 8)
    } else {
        (rsdt, 4)
    };
    let root_table = table(mem, root)?;
    let entries = &root_table[SDT_HEADER_LEN..];
    let mut platform = Platform::default();
    platform.oem_id.copy_from_slice(&head[9..15]);
    let mut found_madt = false;
    for chunk in entries.chunks_exact(entry_size) {
        let address = if entry_size == 8 {
            u64_at(chunk, 0)
        } else {
            u64::from(u32_at(chunk, 0))
        };
        let Ok(signature) = read_exact(mem, address, 4) else {
            continue;
        };
        match signature {
            b"APIC" => {
                parse_madt(table(mem, address)?, &mut platform);
                found_madt = true;
            }
            b"HPET" => {
                let hpet = table(mem, address)?;
                if hpet.len() >= 52 {
                    platform.hpet = Some(u64_at(hpet, 44));
                }
            }
            // Optional tables: a damaged one is left out, not fatal.
            b"MCFG" => match table(mem, address) {
                Ok(bytes) => parse_mcfg(bytes, &mut platform),
                Err(error) => ignore(&mut platform, "MCFG", error),
            },
            b"FACP" => match table(mem, address) {
                Ok(bytes) => fadt::apply(bytes, &mut platform),
                Err(error) => ignore(&mut platform, "FACP", error),
            },
            b"IVRS" => match table(mem, address).map(ivrs::parse) {
                Ok(Ok(read)) => platform.ivrs = Some(read),
                // `table` checked the signature, length and checksum already.
                Ok(Err(_)) => ignore(&mut platform, "IVRS", Error::BadChecksum("IVRS")),
                Err(error) => ignore(&mut platform, "IVRS", error),
            },
            _ => {}
        }
    }
    if found_madt {
        Ok(platform)
    } else {
        Err(Error::NoMadt)
    }
}

/// Returns a whole SDT after checking its length and checksum.
fn table(mem: &impl PhysMem, address: u64) -> Result<&[u8], Error> {
    let header = read_exact(mem, address, SDT_HEADER_LEN)?;
    let len = u32_at(header, 4) as usize;
    if len < SDT_HEADER_LEN {
        return Err(Error::BadChecksum("table length"));
    }
    if len > MAX_TABLE_LEN {
        return Err(Error::TableTooLong);
    }
    let bytes = read_exact(mem, address, len)?;
    if checksum_ok(bytes) {
        Ok(bytes)
    } else {
        Err(Error::BadChecksum("system description table"))
    }
}

/// Notes that the optional table `signature` was left out, and why.
fn ignore(platform: &mut Platform, signature: &'static str, error: Error) {
    if platform.ignored.len() < MAX_IGNORED {
        platform.ignored.push((signature, error));
    }
}

fn parse_madt(madt: &[u8], platform: &mut Platform) {
    // A MADT too short for its fixed fields has no entries either.
    if madt.len() < MADT_ENTRIES {
        return;
    }
    platform.local_apic = u64::from(u32_at(madt, SDT_HEADER_LEN));
    let mut offset = MADT_ENTRIES;
    while offset + 2 <= madt.len() {
        let (kind, len) = (madt[offset], madt[offset + 1] as usize);
        if len < 2 || offset + len > madt.len() {
            break;
        }
        let entry = &madt[offset..offset + len];
        match (kind, len) {
            (0, 8..) if u32_at(entry, 4) & 1 == 1 => platform.cpus.push(entry[3]),
            (1, 12..) => platform.io_apics.push(IoApic {
                id: entry[2],
                address: u64::from(u32_at(entry, 4)),
                gsi_base: u32_at(entry, 8),
            }),
            (2, 10..) => platform.overrides.push(Override {
                irq: entry[3],
                gsi: u32_at(entry, 4),
                flags: u16::from_le_bytes([entry[8], entry[9]]),
            }),
            (5, 12..) => platform.local_apic = u64_at(entry, 4),
            _ => {}
        }
        offset += len;
    }
}

/// MCFG: the 36-byte header, 8 reserved bytes, then 16-byte allocation entries
/// (base address u64, segment group u16, start bus u8, end bus u8, reserved u32).
fn parse_mcfg(mcfg: &[u8], platform: &mut Platform) {
    const FIRST_ENTRY: usize = SDT_HEADER_LEN + 8;
    const ENTRY_LEN: usize = 16;
    if mcfg.len() < FIRST_ENTRY {
        return;
    }
    let (entries, _) = mcfg[FIRST_ENTRY..].as_chunks::<ENTRY_LEN>();
    for entry in entries {
        platform.ecam.push(Ecam {
            base: u64_at(entry, 0),
            segment: u16::from_le_bytes([entry[8], entry[9]]),
            start_bus: entry[10],
            end_bus: entry[11],
        });
    }
}

fn checksum_ok(bytes: &[u8]) -> bool {
    bytes.iter().fold(0u8, |sum, &b| sum.wrapping_add(b)) == 0
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn u64_at(bytes: &[u8], offset: usize) -> u64 {
    u64::from(u32_at(bytes, offset)) | (u64::from(u32_at(bytes, offset + 4)) << 32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    /// Fake physical memory: one flat buffer starting at physical address 0.
    struct Flat(Vec<u8>);

    impl PhysMem for Flat {
        fn read(&self, phys: u64, len: usize) -> Option<&[u8]> {
            self.0.get(phys as usize..phys as usize + len)
        }
    }

    fn fix_checksum(bytes: &mut [u8], at: usize) {
        bytes[at] = 0;
        let sum = bytes.iter().fold(0u8, |s, &b| s.wrapping_add(b));
        bytes[at] = 0u8.wrapping_sub(sum);
    }

    fn sdt(signature: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut t = vec![0u8; SDT_HEADER_LEN];
        t[..4].copy_from_slice(signature);
        t.extend_from_slice(body);
        let len = t.len() as u32;
        t[4..8].copy_from_slice(&len.to_le_bytes());
        fix_checksum(&mut t, 9);
        t
    }

    fn madt_body() -> Vec<u8> {
        let mut b = vec![];
        b.extend_from_slice(&0xFEE0_0000u32.to_le_bytes()); // local APIC
        b.extend_from_slice(&1u32.to_le_bytes()); // flags
        b.extend_from_slice(&[0, 8, 0, 0, 1, 0, 0, 0]); // CPU 0, enabled
        b.extend_from_slice(&[0, 8, 1, 1, 0, 0, 0, 0]); // CPU 1, disabled
        b.extend_from_slice(&[1, 12, 7, 0]); // I/O APIC id 7
        b.extend_from_slice(&0xFEC0_0000u32.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&[2, 10, 0, 0]); // IRQ0 -> GSI 2
        b.extend_from_slice(&2u32.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        b.extend_from_slice(&[2, 10, 0, 9]); // IRQ9 -> GSI 9, level, active low
        b.extend_from_slice(&9u32.to_le_bytes());
        b.extend_from_slice(&0b1111u16.to_le_bytes());
        b
    }

    fn hpet_body() -> Vec<u8> {
        let mut b = vec![0u8; 4]; // event timer block id
        b.extend_from_slice(&[0, 64, 0, 0]); // generic address: memory space
        b.extend_from_slice(&0xFED0_0000u64.to_le_bytes());
        b.extend_from_slice(&[0, 0, 0, 0]); // number, min tick, protection
        b
    }

    fn mcfg_body() -> Vec<u8> {
        let mut b = vec![0u8; 8]; // reserved
        b.extend_from_slice(&0xB000_0000u64.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes()); // segment 0
        b.extend_from_slice(&[0, 255]); // buses 0..=255
        b.extend_from_slice(&[0, 0, 0, 0]);
        b
    }

    /// Lays out RSDP v2 at 0, XSDT at 0x100, MADT at 0x200, HPET at 0x400 and
    /// MCFG at 0x600.
    fn machine(include_hpet: bool) -> Flat {
        let mut mem = vec![0u8; 0x800];
        let madt = sdt(b"APIC", &madt_body());
        let hpet = sdt(b"HPET", &hpet_body());
        let mcfg = sdt(b"MCFG", &mcfg_body());
        let mut pointers = 0x200u64.to_le_bytes().to_vec();
        if include_hpet {
            pointers.extend_from_slice(&0x400u64.to_le_bytes());
        }
        pointers.extend_from_slice(&0x600u64.to_le_bytes());
        let xsdt = sdt(b"XSDT", &pointers);
        mem[0x100..0x100 + xsdt.len()].copy_from_slice(&xsdt);
        mem[0x200..0x200 + madt.len()].copy_from_slice(&madt);
        mem[0x400..0x400 + hpet.len()].copy_from_slice(&hpet);
        mem[0x600..0x600 + mcfg.len()].copy_from_slice(&mcfg);
        let mut rsdp = vec![0u8; 36];
        rsdp[..8].copy_from_slice(b"RSD PTR ");
        rsdp[9..15].copy_from_slice(b"KAITST");
        rsdp[15] = 2;
        rsdp[20..24].copy_from_slice(&36u32.to_le_bytes());
        rsdp[24..32].copy_from_slice(&0x100u64.to_le_bytes());
        fix_checksum(&mut rsdp[..20], 8);
        fix_checksum(&mut rsdp, 32);
        mem[..36].copy_from_slice(&rsdp);
        Flat(mem)
    }

    #[test]
    fn parses_madt_and_hpet() {
        let platform = parse(&machine(true), 0).unwrap();
        assert_eq!(platform.local_apic, 0xFEE0_0000);
        assert_eq!(platform.cpus, vec![0]);
        assert_eq!(platform.io_apics.len(), 1);
        assert_eq!(platform.io_apics[0].address, 0xFEC0_0000);
        assert_eq!(platform.overrides.len(), 2);
        assert_eq!(platform.hpet, Some(0xFED0_0000));
        assert_eq!(&platform.oem_id, b"KAITST");
        let vbox = Platform {
            oem_id: *b"VBOX  ",
            ..Platform::default()
        };
        assert!(vbox.virtualbox() && !platform.virtualbox());
        assert_eq!(
            platform.ecam,
            vec![Ecam {
                base: 0xB000_0000,
                segment: 0,
                start_bus: 0,
                end_bus: 255
            }]
        );
    }

    #[test]
    fn routes_isa_irqs_through_overrides() {
        let platform = parse(&machine(false), 0).unwrap();
        assert_eq!(platform.hpet, None);
        let timer = platform.isa_route(0);
        assert_eq!(
            (timer.gsi, timer.active_low, timer.level_triggered),
            (2, false, false)
        );
        let keyboard = platform.isa_route(1);
        assert_eq!((keyboard.gsi, keyboard.active_low), (1, false));
        let acpi = platform.isa_route(9);
        assert!(acpi.active_low && acpi.level_triggered);
        assert_eq!(platform.io_apic_for(1).map(|a| a.id), Some(7));
    }

    #[test]
    fn rejects_corrupt_tables() {
        let mut mem = machine(true);
        mem.0[0x200 + 40] ^= 0xFF; // corrupt the MADT body
        assert_eq!(
            parse(&mem, 0),
            Err(Error::BadChecksum("system description table"))
        );
        let mut mem = machine(true);
        mem.0[0] = b'X';
        assert_eq!(parse(&mem, 0), Err(Error::BadRsdp));
        assert_eq!(parse(&Flat(vec![0; 8]), 0), Err(Error::Unreadable));
    }
}
