//! Confirming a partition's kind from its first sector.

mod common;
use common::*;
use kaimbr::{BpbFault, Found, Kind, Partition, Probe, kind_of, probe};

fn part(ptype: u8, sectors: u64) -> Partition {
    Partition {
        index: 1,
        start: 2048,
        sectors,
        ptype,
        kind: kind_of(ptype),
        active: false,
        logical: false,
    }
}

#[test]
fn each_file_system_is_confirmed_by_its_type_byte() {
    for ss in [512, 4096] {
        for (ptype, s, want) in [
            (0x01, fat12(ss), Found::Fat12),
            (0x06, fat16(ss), Found::Fat16),
            (0x0E, fat16(ss), Found::Fat16),
            (0x0B, fat32(ss), Found::Fat32),
            (0x0C, fat32(ss), Found::Fat32),
            (0x07, exfat(ss, 1_000_000), Found::ExFat),
            (0x07, ntfs(ss, 1_000_000), Found::Ntfs),
            // The EFI system partition is FAT of any width.
            (0xEF, fat12(ss), Found::Fat12),
            (0xEF, fat16(ss), Found::Fat16),
            (0xEF, fat32(ss), Found::Fat32),
        ] {
            let p = part(ptype, 2_000_000);
            assert_eq!(
                probe(&p, &s, ss),
                Probe::Confirmed(want),
                "{ptype:#x} {want:?} {ss}"
            );
        }
    }
}

#[test]
fn a_boot_sector_that_disagrees_with_the_type_byte() {
    let p = |t| part(t, 2_000_000);
    let cases = [
        (0x0C, fat16(512), Kind::Fat32, Found::Fat16),
        (0x06, fat32(512), Kind::Fat16, Found::Fat32),
        (0x01, fat16(512), Kind::Fat12, Found::Fat16),
        (0x06, fat12(512), Kind::Fat16, Found::Fat12),
        (0x07, fat32(512), Kind::ExFatOrNtfs, Found::Fat32),
        (0x0B, ntfs(512, 1000), Kind::Fat32, Found::Ntfs),
        (0x06, exfat(512, 1000), Kind::Fat16, Found::ExFat),
        (0xEF, ntfs(512, 1000), Kind::EfiSystem, Found::Ntfs),
        (0xEF, exfat(512, 1000), Kind::EfiSystem, Found::ExFat),
    ];
    for (t, s, claimed, found) in cases {
        assert_eq!(
            probe(&p(t), &s, 512),
            Probe::Mismatch { claimed, found },
            "{t:#x}"
        );
    }
}

#[test]
fn what_has_no_boot_sector_to_read_is_unchecked() {
    for t in [0x83, 0x82, 0x8E, 0xFD, 0x1B, 0xA5, 0x00, 0xDA] {
        assert_eq!(
            probe(&part(t, 100), &[0; 512], 512),
            Probe::Unchecked,
            "{t:#x}"
        );
    }
}

#[test]
fn a_boot_sector_that_is_not_valid() {
    let p = part(0x0C, 2_000_000);
    let bad = |f: &dyn Fn(&mut Vec<u8>)| {
        let mut s = fat32(512);
        f(&mut s);
        probe(&p, &s, 512)
    };
    let fault = Probe::Invalid;
    assert_eq!(bad(&|s| s[510] = 0), fault(BpbFault::Signature));
    assert_eq!(bad(&|s| s[511] = 0), fault(BpbFault::Signature));
    assert_eq!(bad(&|s| s[11] = 0x01), fault(BpbFault::SectorSize));
    assert_eq!(bad(&|s| s[12] = 0x10), fault(BpbFault::SectorSize));
    assert_eq!(bad(&|s| s[13] = 0), fault(BpbFault::ClusterSize));
    assert_eq!(bad(&|s| s[13] = 3), fault(BpbFault::ClusterSize));
    assert_eq!(bad(&|s| s[13] = 255), fault(BpbFault::ClusterSize));
    assert_eq!(bad(&|s| s[14] = 0), fault(BpbFault::Layout));
    assert_eq!(bad(&|s| s[16] = 0), fault(BpbFault::Layout));
    assert_eq!(bad(&|s| s[16] = 3), fault(BpbFault::Layout));
    assert_eq!(bad(&|s| s[36..40].fill(0)), fault(BpbFault::FatSize));
    assert_eq!(bad(&|s| s[32..36].fill(0)), fault(BpbFault::FatSize));
    // A FAT32 with a root directory table.
    assert_eq!(bad(&|s| s[17] = 1), fault(BpbFault::FatSize));
    // Bigger than the partition that holds it; a FAT bigger than the volume.
    assert_eq!(
        probe(&part(0x0C, 1_999_999), &fat32(512), 512),
        fault(BpbFault::TooBig)
    );
    assert_eq!(
        bad(&|s| s[36..40].copy_from_slice(&u32::MAX.to_le_bytes())),
        fault(BpbFault::Layout)
    );
    assert_eq!(
        probe(&part(0x06, 39_999), &fat16(512), 512),
        fault(BpbFault::TooBig)
    );
    // FAT16 without a root directory table.
    let mut f16 = fat16(512);
    f16[17] = 0;
    f16[18] = 0;
    assert_eq!(
        probe(&part(0x06, 100_000), &f16, 512),
        fault(BpbFault::FatSize)
    );
    // A sector of the wrong length for the disk.
    assert_eq!(probe(&p, &fat32(512), 4096), fault(BpbFault::Signature));
    assert_eq!(
        probe(&p, &fat32(512)[..511], 512),
        fault(BpbFault::Signature)
    );
    assert_eq!(
        probe(&p, &fat32(4096), 4096),
        Probe::Confirmed(Found::Fat32)
    );
    // The BPB says 512 on a 4096-octet disk.
    let mut s = fat32(4096);
    s[11..13].copy_from_slice(&512u16.to_le_bytes());
    assert_eq!(probe(&p, &s, 4096), fault(BpbFault::SectorSize));
    // Nothing recognisable: a signature and nothing else.
    let mut s = vec![0u8; 512];
    s[510] = 0x55;
    s[511] = 0xAA;
    assert_eq!(probe(&p, &s, 512), fault(BpbFault::SectorSize));
}

#[test]
fn exfat_and_ntfs_boot_sectors_that_are_not_valid() {
    let p = part(0x07, 1_000_000);
    let fault = Probe::Invalid;
    let mut s = exfat(512, 1_000_000);
    assert_eq!(probe(&p, &s, 512), Probe::Confirmed(Found::ExFat));
    s[20] = 1; // the must-be-zero area
    assert_eq!(probe(&p, &s, 512), fault(BpbFault::Layout));
    for shift in [0u8, 8, 13, 255] {
        let mut s = exfat(512, 1_000_000);
        s[108] = shift;
        assert_eq!(probe(&p, &s, 512), fault(BpbFault::SectorSize), "{shift}");
    }
    assert_eq!(
        probe(&p, &exfat(512, 1_000_001), 512),
        fault(BpbFault::TooBig)
    );
    assert_eq!(
        probe(&p, &exfat(4096, 1000), 512),
        fault(BpbFault::Signature)
    );
    let mut s = ntfs(512, 1_000_000);
    s[13] = 0;
    assert_eq!(probe(&p, &s, 512), fault(BpbFault::ClusterSize));
    let mut s = ntfs(512, 1_000_000);
    s[11..13].copy_from_slice(&4096u16.to_le_bytes());
    assert_eq!(probe(&p, &s, 512), fault(BpbFault::SectorSize));
    assert_eq!(
        probe(&p, &ntfs(512, 1_000_001), 512),
        fault(BpbFault::TooBig)
    );
    assert_eq!(
        probe(&p, &ntfs(512, u64::MAX), 512),
        fault(BpbFault::TooBig)
    );
}

#[test]
fn random_boot_sectors_never_panic() {
    let mut rng = Rng(0xABCD_EF01_2345_6789);
    let mut kinds = std::collections::BTreeSet::new();
    for i in 0..20_000 {
        let ss = if i % 2 == 0 { 512 } else { 4096 };
        let mut s = match i % 4 {
            0 => fat12(ss),
            1 => fat32(ss),
            2 => exfat(ss, 1000),
            _ => ntfs(ss, 1000),
        };
        for _ in 0..1 + rng.next() % 4 {
            let at = rng.next() as usize % 128;
            s[at] = rng.next() as u8;
        }
        for t in [0x01, 0x06, 0x0B, 0x07, 0xEF] {
            let r = probe(&part(t, rng.next() % 3_000_000), &s, ss);
            kinds.insert(match r {
                Probe::Confirmed(_) => 0,
                Probe::Mismatch { .. } => 1,
                Probe::Invalid(_) => 2,
                Probe::Unchecked => 3,
            });
        }
    }
    assert_eq!(
        kinds.len(),
        3,
        "confirmed, mismatched and invalid all happen"
    );
}
