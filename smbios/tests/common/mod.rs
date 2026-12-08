//! Builders for entry points and structure tables, as a board's firmware
//! lays them out.
#![allow(dead_code)]

/// One structure: its type, handle, the formatted bytes after the header,
/// and its strings.
pub fn structure(kind: u8, handle: u16, body: &[u8], strings: &[&str]) -> Vec<u8> {
    let mut bytes = vec![kind, (4 + body.len()) as u8];
    bytes.extend(handle.to_le_bytes());
    bytes.extend(body);
    if strings.is_empty() {
        bytes.extend([0, 0]);
    } else {
        for s in strings {
            bytes.extend(s.as_bytes());
            bytes.push(0);
        }
        bytes.push(0);
    }
    bytes
}

pub fn end() -> Vec<u8> {
    structure(127, 0xFEFF, &[], &[])
}

fn fix_checksum(bytes: &mut [u8], at: usize) {
    bytes[at] = 0;
    let sum = bytes.iter().fold(0u8, |s, b| s.wrapping_add(*b));
    bytes[at] = 0u8.wrapping_sub(sum);
}

/// A 3.0 entry point of version `major`.`minor` for a table of at most
/// `length` bytes at `address`.
pub fn entry3(major: u8, minor: u8, length: u32, address: u64) -> Vec<u8> {
    let mut e = vec![0u8; 24];
    e[..5].copy_from_slice(b"_SM3_");
    e[6] = 24;
    e[7] = major;
    e[8] = minor;
    e[10] = 1;
    e[12..16].copy_from_slice(&length.to_le_bytes());
    e[16..24].copy_from_slice(&address.to_le_bytes());
    fix_checksum(&mut e, 5);
    e
}

/// A 2.1 entry point of version `major`.`minor` for a table of `length`
/// bytes and `count` structures at `address`.
pub fn entry21(major: u8, minor: u8, length: u16, count: u16, address: u32) -> Vec<u8> {
    let mut e = vec![0u8; 31];
    e[..4].copy_from_slice(b"_SM_");
    e[5] = 31;
    e[6] = major;
    e[7] = minor;
    e[0x10..0x15].copy_from_slice(b"_DMI_");
    e[0x16..0x18].copy_from_slice(&length.to_le_bytes());
    e[0x18..0x1C].copy_from_slice(&address.to_le_bytes());
    e[0x1C..0x1E].copy_from_slice(&count.to_le_bytes());
    e[0x1E] = (major << 4) | minor;
    // The intermediate part ("_DMI_" on) sums to 0 over its 15 bytes.
    fix_checksum(&mut e[0x10..0x1F], 5);
    fix_checksum(&mut e, 4);
    e
}

/// A table like a desktop board's: firmware, system, board, a processor, a
/// slot, two DIMM slots (one empty), an onboard NIC, then the end.
pub fn board() -> Vec<u8> {
    let mut t = Vec::new();
    // Type 0: vendor 1, version 2, start 0xE800, date 3, ROM 0xFF (extended
    // 32 MiB), characteristics, then release 5.17.
    let mut bios = vec![1, 2, 0x00, 0xE8, 3, 0xFF];
    bios.extend([0u8; 8]);
    bios.extend([0, 0, 5, 17, 0xFF, 0xFF]);
    bios.extend(32u16.to_le_bytes());
    t.extend(structure(
        0,
        0,
        &bios,
        &[
            "American Megatrends International, LLC.",
            "1813",
            "09/12/2024",
        ],
    ));
    // Type 1: four strings, a UUID, wake-up, SKU 5, family 6.
    let mut system = vec![1, 2, 3, 4];
    system.extend(0x11u8..0x21);
    system.extend([6, 5, 6]);
    t.extend(structure(
        1,
        1,
        &system,
        &[
            "Micro-Star International Co., Ltd.",
            "MS-7E12",
            "1.0",
            "To be filled by O.E.M.",
            "SKU",
            "Desktop",
        ],
    ));
    // Type 2: a motherboard.
    t.extend(structure(
        2,
        2,
        &[1, 2, 3, 4, 5, 0x09, 0, 0, 3, 0x0A, 0],
        &[
            "Micro-Star International Co., Ltd.",
            "MAG B650 TOMAHAWK WIFI (MS-7D75)",
            "1.0",
            "07D7511_N91E",
            "   ",
        ],
    ));
    // Type 4: socket 1, AMD 2, version 3, 8 cores, 16 threads, populated.
    let mut cpu = vec![1, 3, 0x6B, 2];
    cpu.extend(0x00A2_0F12u64.to_le_bytes());
    cpu.push(3);
    cpu.push(0);
    cpu.extend(100u16.to_le_bytes());
    cpu.extend(5600u16.to_le_bytes());
    cpu.extend(4500u16.to_le_bytes());
    cpu.push(0x41);
    cpu.push(0x06);
    cpu.extend([0u8; 6]);
    cpu.extend([0, 0, 0]);
    cpu.extend([8, 8, 16, 0xFC, 0x02, 0x6B, 0x00]);
    cpu.extend(8u16.to_le_bytes());
    cpu.extend(8u16.to_le_bytes());
    cpu.extend(16u16.to_le_bytes());
    t.extend(structure(
        4,
        4,
        &cpu,
        &[
            "AM5",
            "Advanced Micro Devices, Inc.",
            "AMD Ryzen 7 7700X 8-Core Processor",
        ],
    ));
    // Type 9: PCIE slot 1, x16 PCIe 4, in use, at 0000:01:00.0.
    // Usage 04h: in use.
    let mut slot = vec![1, 0xB6, 0x0D, 4, 4];
    slot.extend(1u16.to_le_bytes());
    slot.extend([0x0C, 0x01]);
    slot.extend(0u16.to_le_bytes());
    slot.extend([0x01, 0x00]);
    t.extend(structure(9, 9, &slot, &["PCI_E1"]));
    // Type 17: 16 GiB DDR5 at 6000, and an empty slot.
    let dimm = |size: u16, strings: u8| {
        let mut d = vec![0x10, 0x00, 0xFE, 0xFF, 64, 0, 64, 0];
        d.extend(size.to_le_bytes());
        d.extend([0x09, 0, 1, 2, 0x22, 0x80, 0x00]);
        d.extend(6000u16.to_le_bytes());
        d.extend([3 * strings, 4 * strings, 0, 5 * strings]);
        d
    };
    t.extend(structure(
        17,
        0x11,
        &dimm(16384, 1),
        &[
            "DIMMA1",
            "P0 CHANNEL A",
            "Kingston",
            "12345678",
            "KF560C36-16",
        ],
    ));
    t.extend(structure(
        17,
        0x12,
        &dimm(0, 0)[..0x11],
        &["DIMMA2", "P0 CHANNEL A"],
    ));
    // Type 41: an onboard Ethernet, enabled, at 0000:0C:00.0.
    let mut nic = vec![1, 0x85, 1];
    nic.extend(0u16.to_le_bytes());
    nic.extend([0x0C, 0x00]);
    t.extend(structure(41, 41, &nic, &["Onboard LAN"]));
    t.extend(end());
    t
}
