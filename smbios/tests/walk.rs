//! A desktop board's table read through both entry points, and each typed
//! view of it.

mod common;

use common::{board, entry3, entry21};
use smbios::types::{
    Baseboard, Bios, MemoryDevice, OnboardDevice, PciAddress, Processor, Slot, System,
};
use smbios::{Format, Structure, Table, entry_point};

fn table(bytes: &[u8]) -> Table<'_> {
    let entry = entry_point(&entry3(3, 7, bytes.len() as u32, 0x8_8000)).unwrap();
    Table::new(&entry, bytes).unwrap()
}

fn find<'a>(table: &Table<'a>, kind: u8) -> Vec<Structure<'a>> {
    let mut found = Vec::new();
    table
        .each(kind, |s| {
            found.push(*s);
            Ok(())
        })
        .unwrap();
    found
}

#[test]
fn both_entry_points_are_read() {
    let three = entry_point(&entry3(3, 7, 4096, 0x1_2345_6000)).unwrap();
    assert_eq!(
        (three.format, three.major, three.minor),
        (Format::V30, 3, 7)
    );
    assert_eq!((three.address, three.length), (0x1_2345_6000, 4096));
    let two = entry_point(&entry21(2, 8, 2000, 40, 0xF_0000)).unwrap();
    assert_eq!(two.format, Format::V21 { count: 40 });
    assert_eq!(
        (two.major, two.minor, two.address, two.length),
        (2, 8, 0xF_0000, 2000)
    );
}

#[test]
fn the_board_s_table_walks_to_its_end() {
    let bytes = board();
    let table = table(&bytes);
    let kinds: Vec<u8> = table.structures().map(|s| s.unwrap().kind).collect();
    assert_eq!(kinds, [0, 1, 2, 4, 9, 17, 17, 41]);
    // The same through a 2.1 entry point, which counts the end too.
    let entry = entry_point(&entry21(2, 8, bytes.len() as u16, 9, 0xF_0000)).unwrap();
    let old = Table::new(&entry, &bytes).unwrap();
    assert_eq!(old.structures().count(), 8);
    assert!(old.structures().all(|s| s.is_ok()));
}

#[test]
fn the_firmware_system_and_board_read() {
    let bytes = board();
    let table = table(&bytes);
    let bios = Bios::parse(&find(&table, 0)[0]).unwrap();
    assert!(bios.vendor.is("American Megatrends International, LLC."));
    assert!(bios.version.is("1813") && bios.release_date.is("09/12/2024"));
    assert_eq!(
        (bios.rom_kib, bios.release),
        (Some(32 * 1024), Some((5, 17)))
    );
    let system = System::parse(&find(&table, 1)[0]).unwrap();
    assert!(system.product.is("MS-7E12") && system.family.is("Desktop"));
    assert_eq!(system.uuid.unwrap()[0], 0x11);
    let board = Baseboard::parse(&find(&table, 2)[0]).unwrap();
    assert!(board.product.is("MAG B650 TOMAHAWK WIFI (MS-7D75)"));
    assert!(board.asset_tag.is_empty(), "spaces clean to nothing");
    assert_eq!(board.board_type, Some(0x0A));
}

#[test]
fn the_processor_slots_memory_and_onboard_devices_read() {
    let bytes = board();
    let table = table(&bytes);
    let cpu = Processor::parse(&find(&table, 4)[0]).unwrap();
    assert!(cpu.socket.is("AM5") && cpu.version.is("AMD Ryzen 7 7700X 8-Core Processor"));
    assert_eq!(
        (cpu.cores, cpu.threads, cpu.max_mhz),
        (Some(8), Some(16), Some(5600))
    );
    assert!(cpu.populated());
    let slot = Slot::parse(&find(&table, 9)[0]).unwrap();
    assert!(slot.designation.is("PCI_E1") && slot.in_use());
    let at = PciAddress {
        segment: 0,
        bus: 1,
        device: 0,
        function: 0,
    };
    assert_eq!((slot.slot_type, slot.address), (0xB6, Some(at)));
    let dimms = find(&table, 17);
    let full = MemoryDevice::parse(&dimms[0]).unwrap();
    assert_eq!(
        (full.size_mib, full.speed, full.memory_type),
        (Some(16384), Some(6000), 0x22)
    );
    assert!(full.manufacturer.is("Kingston") && full.part_number.is("KF560C36-16"));
    let empty = MemoryDevice::parse(&dimms[1]).unwrap();
    assert_eq!(
        (empty.size_mib, empty.speed),
        (Some(0), None),
        "an empty slot, 2.1 length"
    );
    assert!(empty.locator.is("DIMMA2") && empty.manufacturer.is_empty());
    let nic = OnboardDevice::parse(&find(&table, 41)[0]).unwrap();
    assert!(nic.designation.is("Onboard LAN") && nic.enabled);
    assert_eq!(nic.device_type, 5);
    assert_eq!(nic.address.map(|a| a.bus), Some(0x0C));
}

#[test]
fn memory_sizes_in_kib_and_extended_are_read() {
    use common::{end, structure};
    let dimm = |size: u16, extended: u32| {
        let mut d = vec![0u8; 0x1C - 4];
        d[0x0C - 4..0x0E - 4].copy_from_slice(&size.to_le_bytes());
        d.extend(extended.to_le_bytes());
        let mut t = structure(17, 1, &d, &[]);
        t.extend(end());
        t
    };
    let size = |bytes: &[u8]| {
        let s = table(bytes).structures().next().unwrap().unwrap();
        MemoryDevice::parse(&s).unwrap().size_mib
    };
    assert_eq!(size(&dimm(0x7FFF, 65536)), Some(65536));
    assert_eq!(
        size(&dimm(0x8000 | 512, 0)),
        Some(1),
        "512 KiB is not no memory"
    );
    assert_eq!(size(&dimm(0xFFFF, 0)), None, "unknown");
}

#[test]
fn strings_are_cleaned_for_showing() {
    use common::{end, structure};
    let raw: &[u8] = b"  Acme\x1b[31m \xff Board\xe2\x80\x8b\x7f  ";
    let mut t = vec![2, 8, 0, 0, 1, 0, 0, 0];
    t.extend(raw);
    t.extend([0, 0]);
    t.extend(end());
    let board = Baseboard::parse(&table(&t).structures().next().unwrap().unwrap()).unwrap();
    // ESC, DEL and the zero-width space go; the bad byte shows; the ends trim.
    assert_eq!(board.manufacturer.to_string(), "Acme[31m \u{FFFD} Board");
    assert_eq!(board.manufacturer.raw(), raw);
    let _ = structure;
}
