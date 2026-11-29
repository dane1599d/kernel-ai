//! IVRS (plan P6 G61) over QEMU's own tables, captured on a runner from
//! `-device amd-iommu` (see `fixtures/ivrs/README.md`), and over hostile
//! mutations of them: cut, every field at every extreme value, and thousands
//! of random edits with the length and checksum set again so they reach the
//! blocks.

#[path = "hostile/ivrs.rs"]
mod body;
#[path = "../../testkit/hostile.rs"]
mod hostile;

use acpitables::ivrs::{self, Devices, Kind, Special};
use body::{ALLOC_FLOOR, ALLOC_PER_BYTE, ivrs_table, reseal};
use hostile::{XorShift, fuzz, mutate, peak_alloc, sweep_fields, truncations};

/// Each captured table: its variant's name and its bytes.
const FIXTURES: &[(&str, &[u8])] = &[
    ("q35", include_bytes!("fixtures/ivrs/q35.bin")),
    (
        "q35-devices",
        include_bytes!("fixtures/ivrs/q35-devices.bin"),
    ),
    ("q35-xtsup", include_bytes!("fixtures/ivrs/q35-xtsup.bin")),
];

#[test]
fn every_captured_table_reads() {
    for (name, bytes) in FIXTURES {
        let ivrs = ivrs_table(bytes).unwrap_or_else(|| panic!("{name}: {:?}", ivrs::parse(bytes)));
        assert!(!ivrs.blocks.is_empty(), "{name}");
        let iommus = ivrs.iommus();
        assert_eq!(iommus.len(), 1, "{name}: QEMU has one amd-iommu");
        let iommu = iommus[0];
        assert!(iommu.base != 0, "{name}");
        assert!(!iommu.devices.is_empty(), "{name}: no devices covered");
        // The IOMMU's own function is covered.
        assert!(iommu.device(iommu.device_id).is_some(), "{name}");
    }
}

/// Mutations with the header set again, so the blocks are what changes.
#[test]
fn mutated_tables_never_panic_or_overallocate() {
    for (i, (name, bytes)) in FIXTURES.iter().enumerate() {
        let mut rng = XorShift::new(0x1f25 + i as u64);
        for _ in 0..20_000 {
            let mut table = mutate(&mut rng, bytes);
            if rng.below(4) != 0 {
                reseal(&mut table);
            }
            let ((), peak) = peak_alloc(|| {
                ivrs_table(&table);
            });
            assert!(
                peak <= ALLOC_FLOOR + ALLOC_PER_BYTE * table.len(),
                "{name}: {peak} bytes for a {}-byte table",
                table.len()
            );
        }
        fuzz(bytes, 0x1f26 + i as u64, 2_000, |t| {
            ivrs_table(t);
        });
    }
}

#[test]
fn every_field_at_every_extreme_reads_or_is_refused() {
    for (name, bytes) in FIXTURES {
        sweep_fields(bytes, 0..bytes.len(), |_, t| {
            let mut t = t.to_vec();
            reseal(&mut t);
            ivrs_table(&t);
        });
        assert!(ivrs::parse(bytes).is_ok(), "{name}");
    }
}

#[test]
fn every_cut_reads_or_is_refused() {
    for (name, bytes) in FIXTURES {
        truncations(bytes, |cut, t| {
            // As cut, the length no longer matches: refused.
            assert!(
                cut == bytes.len() || ivrs::parse(t).is_err(),
                "{name} at {cut}"
            );
            let mut t = t.to_vec();
            reseal(&mut t);
            ivrs_table(&t);
        });
    }
}

#[test]
fn the_highest_type_is_the_one_kept() {
    for (name, bytes) in FIXTURES {
        let ivrs = ivrs::parse(bytes).unwrap();
        let highest = ivrs.blocks.iter().map(|b| b.kind).max().unwrap();
        assert_eq!(ivrs.iommus()[0].kind, highest, "{name}");
        if ivrs.blocks.iter().any(|b| b.kind != Kind::Fixed10) {
            assert_ne!(ivrs.iommus()[0].efr, 0, "{name}: no EFR image");
        }
    }
}

/// What QEMU's tables hold (`fixtures/ivrs/README.md`): one IOMMU at 00:02.0,
/// described by a 10h and an 11h block, its I/O APIC, and the bridge's alias.
#[test]
fn the_captured_tables_hold_what_qemu_builds() {
    for (name, bytes) in FIXTURES {
        let ivrs = ivrs::parse(bytes).unwrap();
        let kinds: Vec<Kind> = ivrs.blocks.iter().map(|b| b.kind).collect();
        assert_eq!(kinds, [Kind::Fixed10, Kind::Efr11], "{name}");
        let iommu = ivrs.iommus()[0];
        assert_eq!(iommu.device_id, 0x0010, "{name}: 00:02.0");
        assert_eq!(iommu.base, 0xfed8_0000, "{name}");
        assert_eq!(iommu.capability, 0x40, "{name}");
        assert_eq!(
            iommu.specials,
            [Special {
                setting: 0,
                handle: 0,
                source: 0x00a0,
                variety: 1,
            }],
            "{name}: the I/O APIC, as 00:14.0"
        );
        // Both blocks list the same devices.
        assert_eq!(ivrs.blocks[0].devices, ivrs.blocks[1].devices, "{name}");
        // XTSup is EFR bit 2.
        assert_eq!(iommu.efr & 4 != 0, *name == "q35-xtsup", "{name}");
    }
    let devices = ivrs::parse(FIXTURES[1].1).unwrap();
    let iommu = devices.iommus()[0];
    let root_port = iommu.device(0x0150).unwrap();
    assert_eq!((root_port.first, root_port.last), (0x0100, 0x01ff));
    assert_eq!(
        iommu.device(0x0234),
        Some(Devices {
            first: 0x0200,
            last: 0x02ff,
            setting: 0,
            alias: Some(0x0028),
            extended: 0,
        }),
        "the bridge's bus arrives as the bridge, 00:05.0"
    );
    assert_eq!(iommu.device(0x0300), None);
}

#[test]
fn a_damaged_table_says_what_it_dropped() {
    for (name, bytes) in FIXTURES {
        let whole = ivrs_table(bytes).unwrap();
        assert_eq!(whole.dropped, 0, "{name}: a table read whole drops nothing");
        assert_eq!(whole.physical_address_bits(), 40, "{name}");
        assert_eq!(whole.info, 0x2801, "{name}");
        assert_eq!(whole.virtual_address_bits(), 0, "{name}");
        assert_eq!(whole.guest_virtual_size(), 0, "{name}");
        // A second IVHD whose length runs past the table: the first IOMMU is
        // read, and the loss is counted, not silent.
        let mut cut = bytes.to_vec();
        let last = block_starts(&cut).pop().unwrap();
        let len = cut.len() - last + 8;
        cut[last + 2..last + 4].copy_from_slice(&(len as u16).to_le_bytes());
        body::reseal(&mut cut);
        let read = ivrs_table(&cut).unwrap();
        assert!(read.dropped >= 1, "{name}");
        assert_eq!(read.blocks.len(), whole.blocks.len() - 1, "{name}");
    }
}

/// Where each block of `table` starts.
fn block_starts(table: &[u8]) -> Vec<usize> {
    let mut at = 48;
    let mut out = Vec::new();
    while at + 4 <= table.len() {
        out.push(at);
        at += usize::from(u16::from_le_bytes([table[at + 2], table[at + 3]]));
    }
    out
}

/// A table of many blocks with distinct IDs: `iommus` sorts, it does not
/// compare each pair (a 1 MiB table holds about 43,000 24-byte blocks).
#[test]
fn many_blocks_are_not_compared_pairwise() {
    let mut table = vec![0u8; 48];
    table[..4].copy_from_slice(b"IVRS");
    for id in (0..40_000u16).rev() {
        let mut block = [0u8; 24];
        block[0] = 0x10;
        block[2..4].copy_from_slice(&24u16.to_le_bytes());
        block[4..6].copy_from_slice(&id.to_le_bytes());
        table.extend_from_slice(&block);
    }
    body::reseal(&mut table);
    let ivrs = ivrs::parse(&table).unwrap();
    let iommus = ivrs.iommus();
    assert_eq!(iommus.len(), 40_000);
    assert!(iommus.windows(2).all(|w| w[0].device_id < w[1].device_id));
}

/// Firmware memory from 0: an RSDP, an XSDT at 0x100, a MADT at 0x1000 and
/// `ivrs` at 0x2000.
struct Machine(Vec<u8>);

impl acpitables::PhysMem for Machine {
    fn read(&self, phys: u64, len: usize) -> Option<&[u8]> {
        let at = usize::try_from(phys).ok()?;
        self.0.get(at..at.checked_add(len)?)
    }
}

fn machine(ivrs: &[u8]) -> Machine {
    fn seal(mem: &mut [u8], at: usize, len: usize, checksum_at: usize) {
        mem[at + checksum_at] = 0;
        let sum = mem[at..at + len]
            .iter()
            .fold(0u8, |s, &b| s.wrapping_add(b));
        mem[at + checksum_at] = 0u8.wrapping_sub(sum);
    }
    let sdt = |signature: &[u8; 4], body: &[u8]| {
        let mut t = vec![0u8; 36];
        t[..4].copy_from_slice(signature);
        t.extend_from_slice(body);
        let len = t.len() as u32;
        t[4..8].copy_from_slice(&len.to_le_bytes());
        t
    };
    let mut mem = vec![0u8; 0x2000 + ivrs.len()];
    let pointers: Vec<u8> = [0x1000u64, 0x2000]
        .iter()
        .flat_map(|p| p.to_le_bytes())
        .collect();
    let xsdt = sdt(b"XSDT", &pointers);
    mem[0x100..0x100 + xsdt.len()].copy_from_slice(&xsdt);
    seal(&mut mem, 0x100, xsdt.len(), 9);
    // A local APIC at 0xFEE00000 and one enabled CPU.
    let mut body = 0xFEE0_0000u32.to_le_bytes().to_vec();
    body.extend_from_slice(&1u32.to_le_bytes());
    body.extend_from_slice(&[0, 8, 0, 0, 1, 0, 0, 0]);
    let madt = sdt(b"APIC", &body);
    mem[0x1000..0x1000 + madt.len()].copy_from_slice(&madt);
    seal(&mut mem, 0x1000, madt.len(), 9);
    mem[0x2000..].copy_from_slice(ivrs);
    mem[..8].copy_from_slice(b"RSD PTR ");
    mem[15] = 2;
    mem[20..24].copy_from_slice(&36u32.to_le_bytes());
    mem[24..32].copy_from_slice(&0x100u64.to_le_bytes());
    seal(&mut mem, 0, 20, 8);
    seal(&mut mem, 0, 36, 32);
    Machine(mem)
}

/// The kernel's one parse reads the IVRS too (ADR 0007 section 5): QEMU's
/// table comes out as `ivrs::parse` reads it, and a damaged one is left out
/// as if absent, with the rest of the platform kept.
#[test]
fn the_platform_parse_keeps_the_ivrs() {
    let (_, bytes) = FIXTURES[0];
    let platform = acpitables::parse(&machine(bytes), 0).unwrap();
    assert_eq!(platform.ivrs, Some(ivrs::parse(bytes).unwrap()));
    assert_eq!(platform.ivrs.unwrap().iommus().len(), 1);
    assert!(platform.ignored.is_empty());
    let mut damaged = bytes.to_vec();
    damaged[40] ^= 0xff;
    let platform = acpitables::parse(&machine(&damaged), 0).unwrap();
    assert_eq!(platform.ivrs, None);
    assert_eq!(platform.cpus, [0]);
    assert_eq!(
        platform.ignored,
        [(
            "IVRS",
            acpitables::Error::BadChecksum("system description table")
        )]
    );
}

/// `iommu=on` confines only a device its unit's IVHD lists, and QEMU lists
/// only the functions present at boot: with a card at 00:03.0 (behind a
/// root port in `q35-devices`) it is listed, and the bus behind the port
/// too; with none (`q35`), 00:03.0 is not. Its flags are 0x11 (HtTunEn and
/// IotlbSup), so the kernel's Control gets HtTunEn with Coherent.
#[test]
fn qemus_ivhd_lists_the_functions_present_and_no_others() {
    let listed =
        |bytes: &[u8], id: u16| ivrs::parse(bytes).unwrap().iommus()[0].device(id).is_some();
    let (devices, bare) = (FIXTURES[1].1, FIXTURES[0].1);
    assert!(listed(devices, 0x0018));
    assert!(listed(devices, 0x0100));
    assert!(!listed(bare, 0x0018));
    assert!(!listed(bare, 0x0100));
    for (name, bytes) in FIXTURES {
        assert_eq!(
            ivrs::parse(bytes).unwrap().iommus()[0].flags,
            0x11,
            "{name}"
        );
    }
}

/// `iommu=on` refuses a device whose DMA arrives under an alias: behind
/// `q35-devices`' PCI bridge, bus 2 is listed with the bridge's 00:05.0
/// (0x28) as its alias, while the card behind the root port has none.
#[test]
fn a_device_behind_qemus_pci_bridge_is_listed_under_the_bridges_alias() {
    let ivrs = ivrs::parse(FIXTURES[1].1).unwrap();
    let iommu = ivrs.iommus()[0];
    assert_eq!(iommu.device(0x0205).and_then(|d| d.alias), Some(0x0028));
    assert_eq!(iommu.device(0x0100).and_then(|d| d.alias), None);
    assert_eq!(iommu.device(0x0018).and_then(|d| d.alias), None);
}
