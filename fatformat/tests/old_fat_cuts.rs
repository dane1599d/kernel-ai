//! A format over an older FAT12 or FAT16 volume, by the FAT16 path and by the
//! FAT32 path, cut at every write and with the writes of each flush interval
//! landing in other orders. Such a volume has one reserved sector and its first
//! FAT right after it, in the sectors a format zeroes, so every state must be
//! one of three: the older volume exactly as it was (its last sector, outside
//! it, zeroed or not), no volume (a zero sector 0, which nothing mounts: FAT12
//! and FAT16 have no backup boot sector), or the new volume whole. Never the
//! older boot sector over sectors a format has begun to change, which mounts
//! with its two FATs disagreeing and cross-links files at its first write.
//!
//! And the same over an older FAT16 or FAT32 volume whose last sector still
//! holds the boot sector of an NTFS that was there before it (a format that
//! leaves the last sector alone made the FAT volume): ntfs.sys mounts NTFS by
//! that backup when sector 0 is not NTFS, so no state may have sector 0 zero,
//! or the new volume, beside it.

mod common;

use std::collections::BTreeSet;

use common::{Sparse, View, read_back};
use espfat::{FatKind, Volume};
use fatformat::fat16;

/// The partition: 64 MiB of 512-byte sectors, which both paths format.
const SECTORS: u64 = 131_072;

/// Sets entry `n` of a FAT of `bits`-bit entries (12 or 16) to `v`.
fn set(fat: &mut [u8], bits: u32, n: u32, v: u32) {
    let n = n as usize;
    if bits == 16 {
        fat[n * 2..n * 2 + 2].copy_from_slice(&(v as u16).to_le_bytes());
        return;
    }
    // FAT12: entry n at byte n + n / 2, in the low 12 bits of the two bytes
    // there when n is even, the high 12 when odd.
    let at = n + n / 2;
    let word = u16::from_le_bytes([fat[at], fat[at + 1]]);
    let v = v as u16 & 0x0FFF;
    let word = match n % 2 {
        0 => (word & 0xF000) | v,
        _ => (word & 0x000F) | (v << 4),
    };
    fat[at..at + 2].copy_from_slice(&word.to_le_bytes());
}

/// An older FAT12 or FAT16 volume (`bits`) on the whole partition, built by
/// hand as fatgen103 lays one out: one reserved sector, two FATs, a root of
/// 512 entries, clusters of `spc` sectors. The root holds a label and BIG.BIN,
/// chained through `chain`, which starts in clusters whose entries are in the
/// first FAT's first sectors and ends in the last cluster, in the last 768
/// KiB: what a format zeroes first, at both ends.
fn old_volume(bits: u32, spc: u32, chain: &[u32]) -> Sparse {
    let root = 32u64;
    // The smallest FAT with an entry for every cluster it leaves room for.
    let (fat, clusters) = (1u64..)
        .map(|fat| (fat, (SECTORS - 1 - 2 * fat - root) / u64::from(spc)))
        .find(|&(fat, n)| fat * 512 * 8 >= (n + 2) * u64::from(bits))
        .unwrap();
    let clusters = clusters as u32;
    let root_start = 1 + 2 * fat;
    let data_start = root_start + root;
    let mut d = Sparse::new(512, SECTORS);
    let mut b = vec![0u8; 512];
    b[..3].copy_from_slice(&[0xEB, 0x3C, 0x90]);
    b[3..11].copy_from_slice(b"MSDOS5.0");
    b[11..13].copy_from_slice(&512u16.to_le_bytes());
    b[13] = spc as u8;
    b[14..16].copy_from_slice(&1u16.to_le_bytes());
    b[16] = 2;
    b[17..19].copy_from_slice(&512u16.to_le_bytes());
    b[21] = 0xF8;
    b[22..24].copy_from_slice(&(fat as u16).to_le_bytes());
    b[24..26].copy_from_slice(&63u16.to_le_bytes());
    b[26..28].copy_from_slice(&255u16.to_le_bytes());
    // 131,072 sectors do not fit TotSec16: TotSec32.
    b[32..36].copy_from_slice(&(SECTORS as u32).to_le_bytes());
    b[36] = 0x80;
    b[38] = 0x29;
    b[39..43].copy_from_slice(&0x0BAD_F00Du32.to_le_bytes());
    b[43..54].copy_from_slice(b"OLD VOLUME ");
    b[54..62].copy_from_slice(if bits == 12 { b"FAT12   " } else { b"FAT16   " });
    b[510] = 0x55;
    b[511] = 0xAA;
    d.store(0, &b);
    // Both FATs: the media entry, the end mark, and the file's chain.
    let end = (1u32 << bits) - 1;
    let mut table = vec![0u8; fat as usize * 512];
    set(&mut table, bits, 0, (end & !0xFF) | 0xF8);
    set(&mut table, bits, 1, end);
    for (i, &c) in chain.iter().enumerate() {
        assert!((2..=clusters + 1).contains(&c), "{c}");
        set(
            &mut table,
            bits,
            c,
            chain.get(i + 1).copied().unwrap_or(end),
        );
    }
    for copy in 0..2 {
        for (n, s) in table.chunks(512).enumerate() {
            d.store(1 + copy * fat + n as u64, s);
        }
    }
    // The root: the label, then BIG.BIN; then its clusters.
    let cluster = spc as usize * 512;
    let data: Vec<u8> = (0..chain.len() * cluster - 100)
        .map(|i| (i * 7 + i / 509) as u8)
        .collect();
    let mut r = vec![0u8; 512];
    r[..11].copy_from_slice(b"OLD VOLUME ");
    r[11] = 0x08;
    r[32..43].copy_from_slice(b"BIG     BIN");
    r[43] = 0x20;
    r[58..60].copy_from_slice(&(chain[0] as u16).to_le_bytes());
    r[60..64].copy_from_slice(&(data.len() as u32).to_le_bytes());
    d.store(root_start, &r);
    for (i, &c) in chain.iter().enumerate() {
        let first = data_start + u64::from(c - 2) * u64::from(spc);
        let part = data[i * cluster..].chunks(512).take(spc as usize);
        for (n, chunk) in part.enumerate() {
            let mut s = vec![0u8; 512];
            s[..chunk.len()].copy_from_slice(chunk);
            d.store(first + n as u64, &s);
        }
    }
    // The chain's first entries are in the first FAT's sectors under 32, and
    // its last cluster is the volume's last, in the last 768 KiB.
    assert!(1 + u64::from(chain[0]) * u64::from(bits) / 8 / 512 < 32);
    let last = *chain.last().unwrap();
    assert_eq!(last, clusters + 1);
    let last_lba = data_start + u64::from(last - 2) * u64::from(spc);
    assert!(last_lba >= SECTORS - 1536 && last_lba + u64::from(spc) <= SECTORS);
    // espfat reads it, and the file through either FAT.
    let kind = if bits == 12 {
        FatKind::Fat12
    } else {
        FatKind::Fat16
    };
    {
        let mut v = Volume::open_read_only(View::raw(&d), 0, SECTORS).unwrap();
        assert_eq!((v.geometry().kind, v.geometry().clusters), (kind, clusters));
        for copy in 0..2 {
            v.read_through(copy).unwrap();
            assert_eq!(v.read_file("big.bin", 1 << 20).unwrap(), data);
        }
    }
    d
}

/// FAT16 with 2 KiB clusters, as fatgen103's table has it at 64 MiB: a FAT of
/// 128 sectors (1 to 128), so a format's zeros of sectors 1 to 31 are the first
/// FAT's first 31 sectors, where clusters 2 to 7,935 have their entries.
fn old_fat16() -> Sparse {
    old_volume(16, 4, &[2, 3, 700, 1_500, 32_000, 32_696])
}

/// FAT12 with 32 KiB clusters (2,047 of them): FATs of 7 sectors (1 to 7 and 8
/// to 14) and the root at 15 to 46, so a format's zeros of sectors 1 to 31 are
/// both FATs and the root's first half. Cluster 341's entry straddles the
/// FAT's first two sectors.
fn old_fat12() -> Sparse {
    old_volume(12, 64, &[2, 3, 341, 1_000, 2_048])
}

/// An NTFS boot sector as the last sector holds NTFS's backup of it: the OEM
/// name `NTFS    ` and 0xAA55, which is what ntfs.sys checks.
fn ntfs_boot() -> Vec<u8> {
    let mut s = vec![0u8; 512];
    s[..3].copy_from_slice(&[0xEB, 0x52, 0x90]);
    s[3..11].copy_from_slice(b"NTFS    ");
    s[11..13].copy_from_slice(&512u16.to_le_bytes());
    s[13] = 8;
    s[21] = 0xF8;
    s[40..48].copy_from_slice(&(SECTORS - 1).to_le_bytes());
    s[510] = 0x55;
    s[511] = 0xAA;
    s
}

/// `old` with an older NTFS's backup boot sector still in its last sector,
/// which the FAT volume on it does not use (free space: past its last cluster,
/// or in a free one).
fn stale_ntfs(mut old: Sparse) -> Sparse {
    assert!(old.is_zero(SECTORS - 1), "the last sector is the volume's");
    let ntfs = ntfs_boot();
    assert_eq!(
        (&ntfs[3..11], &ntfs[510..]),
        (&b"NTFS    "[..], &[0x55, 0xAA][..])
    );
    old.store(SECTORS - 1, &ntfs);
    old
}

/// An older FAT32 volume on the whole partition, as the FAT32 path lays one
/// out, with a label and a serial of its own. Its last sector is in its last
/// cluster, which is free: only the root (cluster 2) is in use.
fn old_fat32() -> Sparse {
    let mut d = Sparse::new(512, SECTORS);
    let o = fatformat::Options {
        serial: 0x0BAD_F00D,
        label: Some("OLD VOLUME"),
        hidden: 0,
        align_data: false,
    };
    let l = fatformat::format(&mut d, &o).unwrap();
    let end = l.data_start() + u64::from(l.clusters) * u64::from(l.sectors_per_cluster);
    assert_eq!(end, SECTORS);
    {
        let mut v = Volume::open_read_only(View::raw(&d), 0, SECTORS).unwrap();
        assert_eq!(v.check().unwrap().named, 1);
    }
    d
}

/// What a state of the partition is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Found {
    Old,
    Nothing,
    New,
}

/// The first few sectors where `a` and `b` differ.
fn changed(a: &Sparse, b: &Sparse) -> Vec<u64> {
    let lbas: BTreeSet<u64> = a.map.keys().chain(b.map.keys()).copied().collect();
    lbas.into_iter()
        .filter(|lba| a.map.get(lba) != b.map.get(lba))
        .take(4)
        .collect()
}

/// Which of the three `disk` is, failing on anything else: the older boot
/// sector only over the older volume as it was, every sector of it but the
/// last, which may be zeroed; a zero sector 0, which espfat does not mount;
/// otherwise the new volume, which `whole` reads back whole. Once sector 0 is
/// not the older one's, the last sector is zero.
fn found(disk: &Sparse, old: &Sparse, whole: &dyn Fn(&Sparse), at: &str) -> Found {
    let boot = disk.get(0);
    if boot == old.get(0) {
        // The last sector sorts last, so `changed` names it only when it
        // names nothing else, or along with what it does.
        let changed: Vec<u64> = changed(disk, old)
            .into_iter()
            .filter(|&lba| lba != SECTORS - 1 || !disk.is_zero(lba))
            .collect();
        assert!(
            changed.is_empty(),
            "{at}: the older boot sector over changed sectors {changed:?}"
        );
        return Found::Old;
    }
    // An older NTFS's backup boot sector in the last sector, which ntfs.sys
    // mounts by when sector 0 is not NTFS, is never beside a zero sector 0 or
    // the new volume.
    assert!(
        disk.is_zero(SECTORS - 1),
        "{at}: sector 0 is not the older one's, the last sector is not zero ({:?})",
        &disk.get(SECTORS - 1)[3..11]
    );
    if boot.iter().all(|&b| b == 0) {
        let opened = Volume::open_read_only(View::raw(disk), 0, SECTORS);
        assert!(
            matches!(opened, Err(espfat::Error::NotFat32(_))),
            "{at}: a zero sector 0 mounts"
        );
        return Found::Nothing;
    }
    whole(disk);
    Found::New
}

/// Which path formats the partition.
#[derive(Clone, Copy)]
enum Path {
    Fat16,
    Fat32,
}

/// The check that a state is the new volume whole.
type Whole = Box<dyn Fn(&Sparse)>;
/// A format's writes and flushes, in order (`None` is a flush).
type Log = Vec<Option<(u64, Vec<u8>)>>;

/// Formats over `old` by `path`, logging, and returns the log and the check
/// of the new volume whole: its type and size, no BIG.BIN, and on FAT32 one
/// cluster named (the root) and none leaked.
fn format_logged(old: &Sparse, path: Path) -> (Log, Whole) {
    let mut d = old.clone();
    d.keep_log = true;
    let whole: Whole = match path {
        Path::Fat16 => {
            let o = fat16::Options {
                serial: 0x1234_ABCD,
                label: Some("KAI SD"),
                hidden: 0,
            };
            let l = fat16::format(&mut d, &o).unwrap();
            Box::new(move |disk: &Sparse| {
                let mut v = read_back(disk, &l);
                assert_eq!(
                    v.read_file("big.bin", 1 << 20),
                    Err(espfat::Error::NotFound)
                );
            })
        }
        Path::Fat32 => {
            let o = fatformat::Options {
                serial: 0x1234_ABCD,
                label: Some("KAI USB"),
                hidden: 0,
                align_data: false,
            };
            let l = fatformat::format(&mut d, &o).unwrap();
            Box::new(move |disk: &Sparse| {
                let mut v = Volume::open_read_only(View::raw(disk), 0, SECTORS).unwrap();
                let g = v.geometry();
                assert_eq!((g.kind, g.clusters), (FatKind::Fat32, l.clusters));
                assert_eq!(
                    v.read_file("big.bin", 1 << 20),
                    Err(espfat::Error::NotFound)
                );
                let u = v.check().unwrap();
                assert_eq!((u.named, u.leaked, u.bad), (1, 0, 0));
            })
        }
    };
    (d.log, whole)
}

/// Formats over `old` by `path` and checks each state: on top of every earlier
/// flush interval whole, the writes of an interval landing forward (a cut
/// after each write, so every cut of the whole format), backward (the last k,
/// the latest first) and each alone. The older volume only before sector 0's
/// zeros land, the new one only once its boot sector has, and no volume
/// between.
fn every_cut_and_reordering(old: &Sparse, path: Path) {
    let (log, whole) = format_logged(old, path);
    let mut intervals: Vec<Vec<(u64, Vec<u8>)>> = vec![vec![]];
    for op in &log {
        match op {
            Some(w) => intervals.last_mut().unwrap().push(w.clone()),
            None => intervals.push(vec![]),
        }
    }
    intervals.retain(|i| !i.is_empty());
    // The interval that writes the boot sector itself.
    let boot = intervals
        .iter()
        .position(|i| {
            i.iter()
                .any(|(lba, s)| *lba == 0 && s.iter().any(|&b| b != 0))
        })
        .unwrap();
    let mut seen = [0usize; 3];
    let mut check = |disk: &Sparse, n: usize, at: String| {
        let f = found(disk, old, &*whole, &at);
        match f {
            // Interval 1 is sector 0's zeros alone: before them only.
            Found::Old => assert!(n <= 1, "{at}"),
            Found::Nothing => {}
            Found::New => assert!(n >= boot, "{at}: a boot sector too early"),
        }
        seen[f as usize] += 1;
    };
    let mut done = old.clone();
    for (n, interval) in intervals.iter().enumerate() {
        let mut disk = done.clone();
        check(&disk, n, format!("interval {n}, none"));
        for (k, (lba, s)) in interval.iter().enumerate() {
            disk.store(*lba, s);
            check(&disk, n, format!("interval {n}, first {}", k + 1));
        }
        let mut disk = done.clone();
        for (k, (lba, s)) in interval.iter().rev().enumerate() {
            disk.store(*lba, s);
            check(&disk, n, format!("interval {n}, last {}", k + 1));
        }
        let mut disk = done.clone();
        for (k, (lba, s)) in interval.iter().enumerate() {
            let before = disk.get(*lba);
            disk.store(*lba, s);
            check(&disk, n, format!("interval {n}, write {k} alone"));
            disk.store(*lba, &before);
        }
        for (lba, s) in interval {
            done.store(*lba, s);
        }
    }
    whole(&done);
    // Each of the three was seen; the last sector's zeros alone in the first
    // interval, sector 0's alone in the second.
    assert!(seen.iter().all(|&n| n > 0), "{seen:?}");
    assert_eq!(intervals[0], [(SECTORS - 1, vec![0u8; 512])]);
    assert_eq!(intervals[1], [(0, vec![0u8; 512])]);
    assert_eq!(
        (boot, intervals.len()),
        match path {
            Path::Fat16 => (4, 5),
            Path::Fat32 => (4, 6),
        }
    );
}

#[test]
fn an_older_fat16_volume_formatted_as_fat16_is_whole_or_gone_at_every_cut() {
    every_cut_and_reordering(&old_fat16(), Path::Fat16);
}

#[test]
fn an_older_fat16_volume_formatted_as_fat32_is_whole_or_gone_at_every_cut() {
    every_cut_and_reordering(&old_fat16(), Path::Fat32);
}

#[test]
fn an_older_fat12_volume_formatted_as_fat16_is_whole_or_gone_at_every_cut() {
    every_cut_and_reordering(&old_fat12(), Path::Fat16);
}

#[test]
fn an_older_fat12_volume_formatted_as_fat32_is_whole_or_gone_at_every_cut() {
    every_cut_and_reordering(&old_fat12(), Path::Fat32);
}

#[test]
fn a_stale_ntfs_record_under_an_older_fat16_volume_formatted_as_fat16_is_never_exposed() {
    every_cut_and_reordering(&stale_ntfs(old_fat16()), Path::Fat16);
}

#[test]
fn a_stale_ntfs_record_under_an_older_fat16_volume_formatted_as_fat32_is_never_exposed() {
    every_cut_and_reordering(&stale_ntfs(old_fat16()), Path::Fat32);
}

#[test]
fn a_stale_ntfs_record_under_an_older_fat32_volume_formatted_as_fat16_is_never_exposed() {
    every_cut_and_reordering(&stale_ntfs(old_fat32()), Path::Fat16);
}

#[test]
fn a_stale_ntfs_record_under_an_older_fat32_volume_formatted_as_fat32_is_never_exposed() {
    every_cut_and_reordering(&stale_ntfs(old_fat32()), Path::Fat32);
}
