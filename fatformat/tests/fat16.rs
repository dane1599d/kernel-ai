//! fatformat's FAT16 path against fatgen103 and against espfat: the layout by
//! Microsoft's FAT16 table and formula, the boot sector byte for byte at the
//! specification's offsets, every image read back with espfat's
//! `open_read_only` (a file put on it by hand included), and what a power cut
//! at each write leaves.

mod common;

use common::{Sparse, fatgen16, put_file, read_back};
use espfat::{FatKind, Volume};
use fatformat::fat16::{self, Layout, Options, format, plan};

const OPTS: Options<'static> = Options {
    serial: 0x1234_ABCD,
    label: Some("KAI SD"),
    hidden: 2048,
};

/// Formats a blank partition and reads it back.
fn formatted(ss: usize, sectors: u64, o: &Options<'_>) -> (Sparse, Layout) {
    let mut d = Sparse::new(ss, sectors);
    let l = format(&mut d, o).unwrap();
    read_back(&d, &l);
    (d, l)
}

/// The layout at sizes where fatgen103's formula leaves the FAT one entry
/// short (8,769 and 4,104) or two (8,771), worked out by hand from its steps
/// rather than by the rule the test below shares with the layout: (sectors
/// per cluster, FAT sectors, clusters).
fn by_hand(ss: usize, sectors: u64) -> Option<(u32, u32, u32)> {
    match (ss, sectors) {
        // 1 KiB clusters (2 sectors), root 32. TmpVal1 = 8,769 - 33 = 8,736,
        // TmpVal2 = 256 * 2 + 2 = 514, FATSz = ceil(8,736 / 514) = 17, of 4,352
        // entries, for (8,736 - 34) / 2 = 4,351 clusters and entries 0 and 1:
        // 4,353, one short. 18 sectors leave (8,736 - 36) / 2 = 4,350.
        (512, 8_769) => Some((2, 18, 4_350)),
        // The same with 8,738: 17 sectors, 4,352 entries, for 4,352 clusters
        // and two: two short. 18 sectors leave (8,738 - 36) / 2 = 4,351.
        (512, 8_771) => Some((2, 18, 4_351)),
        // 2 KiB clusters, so one 4 KiB sector; root 4. TmpVal1 = 4,104 - 5 =
        // 4,099, TmpVal2 = 2,048 + 2 = 2,050, FATSz = ceil(4,099 / 2,050) = 2,
        // of 4,096 entries, for 4,099 - 4 = 4,095 clusters and two: 4,097, one
        // short. 3 sectors leave 4,099 - 6 = 4,093.
        (4096, 4_104) => Some((1, 3, 4_093)),
        _ => None,
    }
}

#[test]
fn the_layout_is_fatgen103s_at_each_end_of_each_row_of_its_table() {
    let mut grown = 0;
    let mut worked = 0;
    for (ss, sectors) in [
        (512usize, 8_401u64),
        (512, 8_769),
        (512, 8_771),
        (512, 32_680),
        (512, 32_681),
        (512, 262_144),
        (512, 262_145),
        (512, 524_288),
        (512, 524_289),
        (512, 1_048_576),
        (512, 1_048_577),
        (512, 2_097_152),
        (512, 2_097_153),
        (512, 4_194_144),
        (4096, 4_096),
        (4096, 4_104),
        (4096, 4_105),
        (4096, 32_768),
        (4096, 32_769),
        (4096, 65_535),
        (4096, 65_536),
        (4096, 131_072),
        (4096, 262_144),
        (4096, 524_268),
    ] {
        let l = plan(ss, sectors).unwrap();
        let (spc, formula, _) = fatgen16(ss as u64, sectors).unwrap();
        assert_eq!(u64::from(l.sectors_per_cluster), spc, "{ss} {sectors}");
        if let Some(want) = by_hand(ss, sectors) {
            assert_eq!(
                (l.sectors_per_cluster, l.fat_sectors, l.clusters),
                want,
                "{ss} {sectors}: by hand"
            );
            assert_eq!(formula + 1, u64::from(want.1), "{ss} {sectors}");
            worked += 1;
        }
        // The formula's FAT, or one sector more where it cannot hold an entry
        // for every cluster and entries 0 and 1.
        let root = 16_384 / ss as u64;
        let count = |fat: u64| (sectors - 1 - 2 * fat - root) / spc;
        let per = ss as u64 / 2;
        let fat = match formula * per >= count(formula) + 2 {
            true => formula,
            false => formula + 1,
        };
        grown += usize::from(fat != formula);
        assert_eq!(u64::from(l.fat_sectors), fat, "{ss} {sectors}");
        assert!(fat * per >= count(fat) + 2);
        // The cluster count as the specification computes it.
        assert_eq!(u64::from(l.clusters), count(fat), "{ss} {sectors}");
        assert_eq!(u64::from(l.root_sectors), root);
        assert_eq!(l.data_start(), 1 + 2 * fat + root);
        assert!((4_087..=65_524).contains(&l.clusters));
        // The cluster is the table's, never under a sector, never over 32 KiB.
        assert!(u64::from(l.sectors_per_cluster) * ss as u64 <= 32_768);
        // Formatted and read back, with a file in cluster 2 and in the last
        // cluster: every cluster has its FAT entry and lies inside the volume.
        let (mut d, l) = formatted(ss, sectors, &OPTS);
        let bytes = (l.sectors_per_cluster as usize * ss) + 1000;
        let data: Vec<u8> = (0..bytes).map(|i| (i * 7 + i / 512) as u8).collect();
        put_file(&mut d, &l, b"EDGES   BIN", &[2, l.clusters + 1], &data);
        let mut v = read_back(&d, &l);
        assert_eq!(
            v.read_file("edges.bin", 1 << 20).unwrap(),
            data,
            "{ss} {sectors}"
        );
    }
    // The formula is short at some of these sizes (8,771 sectors of 512 bytes).
    assert!(grown >= 1);
    assert_eq!(worked, 3);
}

/// The boot sector as fatgen103 gives it, written out by hand at its offsets.
fn expected_boot(ss: u16, spc: u8, fat: u16, sectors: u32, label: &[u8; 11]) -> Vec<u8> {
    let mut b = vec![0u8; ss as usize];
    b[0..3].copy_from_slice(&[0xEB, 0x3C, 0x90]);
    b[3..11].copy_from_slice(b"MSWIN4.1");
    b[11..13].copy_from_slice(&ss.to_le_bytes());
    b[13] = spc;
    b[14..16].copy_from_slice(&1u16.to_le_bytes());
    b[16] = 2;
    b[17..19].copy_from_slice(&512u16.to_le_bytes());
    if sectors < 0x10000 {
        b[19..21].copy_from_slice(&(sectors as u16).to_le_bytes());
    } else {
        b[32..36].copy_from_slice(&sectors.to_le_bytes());
    }
    b[21] = 0xF8;
    b[22..24].copy_from_slice(&fat.to_le_bytes());
    b[24..26].copy_from_slice(&63u16.to_le_bytes());
    b[26..28].copy_from_slice(&255u16.to_le_bytes());
    b[28..32].copy_from_slice(&2048u32.to_le_bytes());
    b[36] = 0x80;
    b[38] = 0x29;
    b[39..43].copy_from_slice(&0x1234_ABCDu32.to_le_bytes());
    b[43..54].copy_from_slice(label);
    b[54..62].copy_from_slice(b"FAT16   ");
    // The FAT32 path's boot code, at 0x3E, with SI at the message: 0x7C00 +
    // 0x3E + 32 = 0x7C5E.
    let stub = [
        0xFC, 0x31, 0xC0, 0x8E, 0xD8, 0xBE, 0x5E, 0x7C, 0xAC, 0x22, 0xC0, 0x74, 0x0B, 0x56, 0xB4,
        0x0E, 0xBB, 0x07, 0x00, 0xCD, 0x10, 0x5E, 0xEB, 0xF0, 0x32, 0xE4, 0xCD, 0x16, 0xCD, 0x18,
        0xEB, 0xFE,
    ];
    b[0x3E..0x3E + 32].copy_from_slice(&stub);
    let msg = b"\r\nNot bootable. Press a key.\r\n\0";
    b[0x5E..0x5E + msg.len()].copy_from_slice(msg);
    b[510] = 0x55;
    b[511] = 0xAA;
    let n = b.len();
    b[n - 2] = 0x55;
    b[n - 1] = 0xAA;
    b
}

#[test]
fn the_boot_sector_fats_and_root_are_byte_for_byte() {
    for (ss, sectors, spc, fat, clusters) in [
        // 16 MiB of 512: TotSec16. 512 MiB: TotSec32.
        (512usize, 32_768u32, 4u8, 32u16, 8_167u32),
        (512, 1_048_576, 16, 256, 65_501),
        // 128 MiB of 4096: TotSec16. 256 MiB: 65,536 sectors, TotSec32.
        (4096, 32_768, 1, 16, 32_731),
        (4096, 65_536, 1, 32, 65_467),
    ] {
        let (d, l) = formatted(ss, u64::from(sectors), &OPTS);
        assert_eq!(
            (l.sectors_per_cluster, l.fat_sectors),
            (u32::from(spc), u32::from(fat))
        );
        assert_eq!(l.clusters, clusters);
        let want = expected_boot(ss as u16, spc, fat, sectors, b"KAI SD     ");
        assert_eq!(d.get(0), want, "{ss} {sectors}");
        // Both FATs: entry 0 the media byte (0xFFF8), entry 1 the end mark with
        // the clean and no-error bits (0xFFFF); every other entry free.
        let mut fat0 = vec![0u8; ss];
        fat0[..4].copy_from_slice(&[0xF8, 0xFF, 0xFF, 0xFF]);
        for copy in 0..2 {
            let start = 1 + copy * u64::from(fat);
            assert_eq!(l.fat_start(copy as u32), start);
            assert_eq!(d.get(start), fat0);
            assert!((1..u64::from(fat)).all(|n| d.is_zero(start + n)));
        }
        // The root, after both FATs: the label entry, then zeros (16 KiB).
        let root = 1 + 2 * u64::from(fat);
        assert_eq!(l.root_start(), root);
        let first = d.get(root);
        assert_eq!(&first[..11], b"KAI SD     ");
        assert_eq!(first[11], 0x08);
        assert!(first[12..].iter().all(|&b| b == 0));
        let root_sectors = 16_384 / ss as u64;
        assert!((1..root_sectors).all(|n| d.is_zero(root + n)));
        // Nothing else holds a byte: the data area and the tail are zero.
        let written: Vec<u64> = d.map.keys().copied().collect();
        assert_eq!(written, [0, 1, 1 + u64::from(fat), root]);
    }
}

#[test]
fn every_byte_of_the_bpb_is_at_fatgen103s_offset() {
    let (d, l) = formatted(512, 1_048_576, &OPTS);
    let s = d.get(0);
    let le = |v: u64, n: usize| v.to_le_bytes()[..n].to_vec();
    // fatgen103's fields for FAT12 and FAT16, by name, offset and size, with
    // the value each must hold here.
    let fields: [(&str, usize, Vec<u8>); 20] = [
        ("BS_jmpBoot", 0, vec![0xEB, 0x3C, 0x90]),
        ("BS_OEMName", 3, b"MSWIN4.1".to_vec()),
        ("BPB_BytsPerSec", 11, le(512, 2)),
        ("BPB_SecPerClus", 13, le(16, 1)),
        ("BPB_RsvdSecCnt", 14, le(1, 2)),
        ("BPB_NumFATs", 16, le(2, 1)),
        ("BPB_RootEntCnt", 17, le(512, 2)),
        ("BPB_TotSec16", 19, le(0, 2)),
        ("BPB_Media", 21, le(0xF8, 1)),
        ("BPB_FATSz16", 22, le(u64::from(l.fat_sectors), 2)),
        ("BPB_SecPerTrk", 24, le(63, 2)),
        ("BPB_NumHeads", 26, le(255, 2)),
        ("BPB_HiddSec", 28, le(2048, 4)),
        ("BPB_TotSec32", 32, le(1_048_576, 4)),
        ("BS_DrvNum", 36, le(0x80, 1)),
        ("BS_Reserved1", 37, le(0, 1)),
        ("BS_BootSig", 38, le(0x29, 1)),
        ("BS_VolID", 39, le(0x1234_ABCD, 4)),
        ("BS_VolLab", 43, b"KAI SD     ".to_vec()),
        ("BS_FilSysType", 54, b"FAT16   ".to_vec()),
    ];
    // The fields tile bytes 0 to 61 with no gap or overlap: every byte of the
    // BPB is checked.
    let mut next = 0;
    for (name, at, want) in &fields {
        assert_eq!(*at, next, "{name}");
        assert_eq!(&s[*at..*at + want.len()], &want[..], "{name}");
        next = at + want.len();
    }
    assert_eq!(next, 62);
    assert_eq!(
        (fat16::RESERVED, fat16::ROOT_ENTRIES),
        (1, 512),
        "fatgen103's FAT16 values"
    );
    // The jump lands on the boot code at 62, and 0xAA55 is at 510.
    assert_eq!(2 + usize::from(s[1]), 62);
    assert_eq!(&s[510..512], &[0x55, 0xAA]);
    assert_eq!(u16::from_le_bytes([s[510], s[511]]), 0xAA55);
}

#[test]
fn no_label_is_no_name_and_no_entry_and_4096_byte_sectors_sign_both_ends() {
    let (d, l) = formatted(
        512,
        32_768,
        &Options {
            label: None,
            ..OPTS
        },
    );
    assert_eq!(&d.get(0)[43..54], b"NO NAME    ");
    assert!(d.is_zero(l.root_start()));
    let (e, _) = formatted(
        512,
        32_768,
        &Options {
            label: Some(""),
            ..OPTS
        },
    );
    assert_eq!(e.map, d.map);
    // A 4096-byte boot sector: 0xAA55 at 510, and at the end of the sector.
    let (d, _) = formatted(4096, 4_096, &OPTS);
    let s = d.get(0);
    assert_eq!(
        (&s[510..512], &s[4094..]),
        (&[0x55, 0xAA][..], &[0x55, 0xAA][..])
    );
    assert!(s[512..4094].iter().all(|&b| b == 0));
}

#[test]
fn the_boot_code_is_where_the_jump_goes() {
    let (d, _) = formatted(512, 32_768, &OPTS);
    let b = d.get(0);
    // EB 3C: 0x3C + 2 = 0x3E, the first byte of the stub, past the BPB's 62.
    assert_eq!(&b[..3], &[0xEB, 0x3C, 0x90]);
    assert_eq!(
        &b[0x3E..0x3E + 8],
        &[0xFC, 0x31, 0xC0, 0x8E, 0xD8, 0xBE, 0x5E, 0x7C]
    );
    let at = 0x3E + 32;
    let end = b[at..].iter().position(|&c| c == 0).unwrap();
    assert_eq!(&b[at..at + end], b"\r\nNot bootable. Press a key.\r\n");
    assert!(at + end < 510);
    assert_eq!(&b[0x3E + 28..0x3E + 32], &[0xCD, 0x18, 0xEB, 0xFE]);
}

#[test]
fn the_formula_alone_leaves_the_fat_two_entries_short_at_8771_sectors() {
    // fatgen103's formula: ceil((8,771 - 33) / 514) = 17 sectors, 4,352
    // entries, for (8,771 - 1 - 34 - 32) / 2 = 4,352 clusters and entries 0
    // and 1. The layout takes 18, and 4,351 clusters.
    assert_eq!(fatgen16(512, 8_771), Some((2, 17, 4_352)));
    let (d, l) = formatted(512, 8_771, &OPTS);
    assert_eq!((l.fat_sectors, l.clusters), (18, 4_351));
    // The same image with the formula's FAT size is one espfat refuses.
    let mut short = d.clone();
    let mut s = short.get(0);
    s[22..24].copy_from_slice(&17u16.to_le_bytes());
    short.store(0, &s);
    assert!(matches!(
        Volume::open_read_only(short, 0, 8_771),
        Err(espfat::Error::NotFat32(
            "the FAT is too small for the clusters"
        ))
    ));
}

/// Marks of other file systems that an older volume on the partition carries,
/// as in the FAT32 tests: an NTFS-style backup boot sector in the last sector,
/// md and ZFS labels near the end, exFAT's backup boot region and an ext
/// superblock near the start.
fn old_marks(d: &mut Sparse) {
    let last = d.sectors - 1;
    let mut ntfs = vec![0u8; 512];
    ntfs[3..11].copy_from_slice(b"NTFS    ");
    ntfs[510] = 0x55;
    ntfs[511] = 0xAA;
    d.store(last, &ntfs);
    d.store(last - 200, &[0xFC, 0x4E, 0x2B, 0xA9].repeat(128));
    d.store(last - 1500, &[0x0C, 0xB1, 0xBA, 0x00].repeat(128));
    let mut exfat = vec![0u8; 512];
    exfat[3..11].copy_from_slice(b"EXFAT   ");
    d.store(12, &exfat);
    d.store(2, &[0x53, 0xEF].repeat(256));
}

fn tail_is_zero(d: &Sparse) -> bool {
    (d.sectors - 1536..d.sectors).all(|lba| d.is_zero(lba))
}

/// Whether something the older volume is found by other than its first sector
/// is still there as it was: in the last 768 KiB, the backup boot sector (6),
/// exFAT's backup (12) or ext's superblock (2).
fn a_backup_is_left(d: &Sparse, old: &Sparse) -> bool {
    let tail = old.map.range(d.sectors - 1536..);
    let start = [2u64, 6, 12]
        .into_iter()
        .filter_map(|lba| old.map.get_key_value(&lba));
    tail.chain(start).any(|(lba, s)| d.map.get(lba) == Some(s))
}

/// Whether every sector of `d` that holds anything is the older volume's own:
/// nothing has landed on it but zeros.
fn only_zeros_landed(d: &Sparse, old: &Sparse) -> bool {
    d.map.iter().all(|(lba, s)| old.map.get(lba) == Some(s))
}

/// `old` with its last sector zeroed: what the format's first step leaves.
fn with_last_zeroed(old: &Sparse) -> Sparse {
    let mut d = old.clone();
    d.store(d.sectors - 1, &vec![0; d.ss]);
    d
}

/// A 64 MiB partition holding a FAT32 volume and other marks, and the log of a
/// FAT16 format over it.
fn old_and_log() -> (Sparse, Sparse) {
    let sectors = 131_072u64;
    let mut old = Sparse::new(512, sectors);
    let o = fatformat::Options {
        serial: 7,
        label: Some("OLD"),
        hidden: 0,
        align_data: false,
    };
    fatformat::format(&mut old, &o).unwrap();
    old_marks(&mut old);
    let mut d = old.clone();
    d.keep_log = true;
    let l = format(&mut d, &OPTS).unwrap();
    assert_eq!(
        (l.sectors_per_cluster, l.fat_sectors, l.clusters),
        (4, 128, 32_695)
    );
    read_back(&d, &l);
    (old, d)
}

#[test]
fn a_cut_at_any_write_leaves_no_boot_sector_until_the_boot_sector() {
    let (old, d) = old_and_log();
    let l = plan(512, old.sectors).unwrap();
    let writes: Vec<(u64, Vec<u8>)> = d.log.iter().flatten().cloned().collect();
    // The last sector's zeros, then sector 0's, then the rest of the tail
    // (1,535 sectors) and sectors 1 to 31, then both FATs and the root, then
    // the boot sector, last.
    assert_eq!(writes[0], (old.sectors - 1, vec![0u8; 512]));
    let zero0_at = writes.iter().position(|(lba, _)| *lba == 0).unwrap();
    assert_eq!(zero0_at, 1);
    let boot_at = writes.iter().rposition(|(lba, _)| *lba == 0).unwrap();
    assert_eq!(boot_at, writes.len() - 1);
    assert_eq!(writes.len(), 2 + 1535 + 31 + 2 * 128 + 32 + 1);
    // The first write of the new volume itself (its first FAT's first sector):
    // every write before it is zeros.
    let new_at = 2 + 1535 + 31;
    assert_eq!(writes[new_at].0, l.fat_start(0));
    assert!(
        writes[..new_at]
            .iter()
            .all(|(_, s)| s.iter().all(|&b| b == 0))
    );
    let flushes: Vec<usize> = d
        .log
        .iter()
        .enumerate()
        .filter(|(_, w)| w.is_none())
        .map(|(i, _)| i)
        .collect();
    assert_eq!(flushes, [1, 3, 1570, 1859, 1861]);
    let old_last = with_last_zeroed(&old);
    let mut disk = old.clone();
    for cut in 0..=writes.len() {
        if let Some((lba, data)) = cut.checked_sub(1).map(|i| &writes[i]) {
            disk.store(*lba, data);
        }
        // Where sector 0 is zero, the last sector is zero too: NTFS's backup
        // boot sector there, which ntfs.sys mounts by when sector 0 is not
        // NTFS, is never left beside a zero sector 0.
        if disk.is_zero(0) {
            assert!(
                disk.is_zero(old.sectors - 1),
                "cut {cut}: sector 0 is zero, the last sector is not"
            );
        }
        // While anything an older volume is found by other than sector 0 is
        // left (the tail, the backup boot sector, exFAT's backup, ext's),
        // nothing but zeros has landed; from the new volume's first write on,
        // all of it is zero.
        if a_backup_is_left(&disk, &old) {
            assert!(only_zeros_landed(&disk, &old), "cut {cut}");
        }
        if cut > new_at {
            assert!(tail_is_zero(&disk), "cut {cut}");
            assert!(
                (1..32).all(|lba| disk.get(lba)[..2] != [0x53, 0xEF]),
                "cut {cut}"
            );
            assert!(disk.is_zero(6) && disk.is_zero(12), "cut {cut}");
        }
        let opened = Volume::open_read_only(&mut disk, 0, old.sectors);
        match cut {
            // Until sector 0 is zeroed the older volume is whole, and nothing
            // else has been written but the last sector's zeros.
            c if c <= zero0_at => {
                assert_eq!(opened.unwrap().geometry().kind, FatKind::Fat32);
                let want = if c == 0 { &old } else { &old_last };
                assert!(disk.map == want.map, "cut {c}");
            }
            // Then no boot sector: not a volume, not half of one.
            c if c <= boot_at => {
                assert!(matches!(opened, Err(espfat::Error::NotFat32(_))), "cut {c}");
            }
            // The boot sector in: the whole FAT16 volume.
            _ => {
                let mut v = opened.unwrap();
                assert_eq!(v.geometry().kind, FatKind::Fat16);
                assert_eq!(v.geometry().clusters, l.clusters);
                assert_eq!(v.read_file("nothing", 1), Err(espfat::Error::NotFound));
            }
        }
    }
    read_back(&disk, &l);
}

#[test]
fn a_device_that_reorders_inside_a_flush_interval_leaves_nothing_half_valid() {
    // Between two flushes any subset of the writes may land, in any order: on
    // top of every earlier interval whole, apply the last k writes of an
    // interval in reverse (so the ones written last land without the others).
    let (old, d) = old_and_log();
    let l = plan(512, old.sectors).unwrap();
    let mut intervals: Vec<Vec<(u64, Vec<u8>)>> = vec![vec![]];
    for op in &d.log {
        match op {
            Some(w) => intervals.last_mut().unwrap().push(w.clone()),
            None => intervals.push(vec![]),
        }
    }
    intervals.retain(|i| !i.is_empty());
    assert_eq!(intervals.len(), 5);
    let old_last = with_last_zeroed(&old);
    let mut done = old.clone();
    let mut checked = 0;
    for (n, interval) in intervals.iter().enumerate() {
        for k in (0..=interval.len()).step_by(if interval.len() > 100 { 7 } else { 1 }) {
            let mut disk = done.clone();
            for (lba, data) in interval.iter().rev().take(k) {
                disk.store(*lba, data);
            }
            // The older boot sector only over the older volume as it was (its
            // last sector zeroed or not), and beside what it is found by other
            // than sector 0 nothing but zeros.
            if disk.get(0) == old.get(0) {
                assert!(
                    disk.map == old.map || disk.map == old_last.map,
                    "interval {n}, last {k}"
                );
            }
            // Sector 0 is zero only where the last sector is.
            if disk.is_zero(0) {
                assert!(
                    disk.is_zero(old.sectors - 1),
                    "interval {n}, last {k}: sector 0 is zero, the last sector is not"
                );
            }
            if a_backup_is_left(&disk, &old) {
                assert!(only_zeros_landed(&disk, &old), "interval {n}, last {k}");
            }
            // The new boot sector is there only when the volume it names is whole.
            if disk.get(0)[39..43] == 0x1234_ABCDu32.to_le_bytes() {
                assert_eq!(n, 4, "interval {n}, last {k}: a boot sector too early");
                read_back(&disk, &l);
            } else {
                assert_ne!(
                    Volume::open_read_only(&mut disk, 0, old.sectors)
                        .map(|v| v.geometry().kind)
                        .ok(),
                    Some(FatKind::Fat16),
                    "interval {n}, last {k}"
                );
            }
            checked += 1;
        }
        for (lba, data) in interval {
            done.store(*lba, data);
        }
    }
    assert!(checked > 250, "{checked}");
}
