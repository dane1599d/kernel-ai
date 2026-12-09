//! FAT16, for SD cards and sticks too small for FAT32 (P6 §6.4 H-3): the layout
//! by fatgen103's FAT16 table and formula, and [`format`], which writes it.
//!
//! The layout, as Microsoft's FAT specification (fatgen103) gives it:
//! - the cluster size comes from its FAT16 table by the volume's size in
//!   512-byte units: up to 8,400 units is too small ([`Error::TooSmall`]), then
//!   1 KiB clusters up to 32,680 units (16 MB), 2 KiB up to 262,144 (128 MB),
//!   4 KiB up to 524,288 (256 MB), 8 KiB up to 1,048,576 (512 MB), 16 KiB up to
//!   2,097,152 (1 GB) and 32 KiB up to 4,194,304 (2 GB); past that FAT32 is the
//!   only fit ([`Error::UseFat32`]). The rows past 512 MB are the ones
//!   fatgen103 keeps for a FAT16 that is asked for, which a call here is. A
//!   cluster is never less than a sector, so with 4096-byte sectors the first
//!   three rows are one sector;
//! - one reserved sector (the boot sector), two FATs and a root directory of
//!   512 entries of 32 bytes (16 KiB: 32 sectors of 512 bytes, 4 of 4096), in
//!   that order, then the data area;
//! - the FAT's size by fatgen103's formula: `TmpVal1 = sectors - (1 + root)`,
//!   `TmpVal2 = 256 * SecPerClus + 2` (256 is a 512-byte sector's 16-bit
//!   entries: `sector_size / 2`), `FATSz = ceil(TmpVal1 / TmpVal2)`. That
//!   counts an entry for each data cluster but not entries 0 and 1, so at some
//!   sizes it is up to two entries short (8,771 sectors of 512 bytes: 17 sectors
//!   of 256 entries for 4,352 clusters and the two reserved ones); the FAT is
//!   then one sector larger, so every cluster has its entry;
//! - the cluster count exactly as the specification computes it: the sectors
//!   after the reserved sector, both FATs and the root, divided by the cluster
//!   size, rounded down. Under 4,087 is [`Error::TooSmall`] (this crate writes
//!   no FAT12): fatgen103 and Linux call 4,085 and 4,086 FAT16, but Windows'
//!   fastfat counts under 4,087 as FAT12 and FatFs 4,085 and under (its
//!   `MAX_FAT12`, 0xFF5), and a FAT16 volume one of them takes for FAT12 is
//!   corrupted by its first write (dosfstools has the same floor). Over 65,524
//!   is FAT32 ([`Error::UseFat32`]);
//! - the boot sector has the BPB's FAT16 fields: RootEntCnt 512, TotSec16 when
//!   the count is under 0x10000 and TotSec32 otherwise (the other one 0),
//!   FATSz16, drive 0x80, the extended signature 0x29, the caller's serial, the
//!   label, `FAT16   `, the boot code of the FAT32 path at 0x3E (where the jump
//!   `EB 3C 90` lands) and 0xAA55 at 510 (and at the end of a 4096-byte sector);
//! - FAT entries 0 and 1 are `0xFFF8` (the media byte `0xF8`) and the end mark
//!   `0xFFFF` (the volume clean, no error); the rest are free. The root is empty
//!   but for the label's entry, and no label is `NO NAME    ` with no entry, as
//!   on the FAT32 path ([`crate::Options::label`] says which bytes a label may
//!   have).
//!
//! What is written, exactly: sectors 0 to 31 (the boot sector and the start of
//! the FATs; with 4096-byte sectors on a small volume these reach the first
//! free clusters, which only get zeros), both FATs, the root directory and the
//! last 768 KiB of the partition ([`TAIL_BYTES`]). Nothing else.
//!
//! What a power cut leaves. FAT16 has no FSInfo and no backup boot sector, so
//! the order is the FAT32 path's without them:
//! 1. the last sector is overwritten with zeros, and flushed, before anything
//!    else is written: NTFS keeps its backup boot sector there, which ntfs.sys
//!    mounts the volume by when sector 0 is not NTFS, so it is gone before
//!    sector 0 is. No FAT12, FAT16, FAT32, exFAT or ext volume keeps anything
//!    it is found by there;
//! 2. sector 0 is overwritten with zeros, and flushed, before anything but the
//!    last sector is written. An older FAT12 or FAT16 volume has its first FAT
//!    in sectors 1 and up (on a small one its second FAT and root too), so
//!    zeroing them under its whole boot sector would leave a volume that mounts
//!    with its two FATs disagreeing, whose first write cross-links files;
//! 3. the rest of the last 768 KiB and sectors 1 to 31 are overwritten with
//!    zeros, and flushed: that removes the rest of what an older file system is
//!    found by other than its first sector (a FAT32 backup boot sector at 6,
//!    exFAT's backup boot region, ext's and md's superblocks and ZFS's labels
//!    at the end; the crate's docs list them);
//! 4. both FATs and the root directory, then a flush;
//! 5. the boot sector, then a flush.
//!
//! A cut before sector 0's zeros land leaves the older volume as it was, its
//! last sector zeroed or not (on an older FAT volume that is free space, or one
//! sector of the file or directory in its last cluster (zeros only; its FATs are
//! untouched), never what the volume is found by); from sector 0's
//! zeros until the boot sector lands, a cut leaves a partition with no boot
//! sector and nothing a FAT driver finds; after step 5 the volume is whole. A
//! driver that finds an older volume by something other than sector 0 (exFAT's
//! backup boot region, ext's superblock) can find it in steps 2 and 3 with
//! nothing but zeros landed on it, and NTFS's backup in the last sector is
//! zero before sector 0 is; step 3 is flushed before step 4 so that a device
//! that reorders writes inside one flush interval cannot land a FAT or the
//! root beside such a backup. The boot sector is written only after a flush,
//! so the same device cannot land it early either.
//!
//! Every write is checked against the partition's size by the one function that
//! writes, so none reaches past the last sector.

use crate::layout::FATS;
use crate::write::{TAIL_BYTES, boot_code, label11, put_u16, put_u32, sign};
use crate::{BlockDev, Error, MAX_SECTOR};

/// Reserved sectors: fatgen103 says a FAT16 volume has one, the boot sector.
pub const RESERVED: u32 = 1;
/// Entries in the fixed root directory, fatgen103's value for FAT16.
pub const ROOT_ENTRIES: u32 = 512;
/// FAT16's fewest clusters, as Windows counts them: fatgen103 and Linux make
/// 4,085 and 4,086 FAT16 too, but Windows' fastfat takes under 4,087 for FAT12
/// and FatFs 4,085 and under, so a volume with fewer is refused.
pub const MIN_CLUSTERS: u32 = 4_087;
/// FAT16's most clusters: a volume with more is FAT32.
pub const MAX_CLUSTERS: u32 = 65_524;
/// The largest cluster fatgen103 allows, in bytes.
const MAX_CLUSTER_BYTES: u64 = 32 * 1024;
/// Sectors at the start of the partition zeroed: sector 0 in step 2, the rest
/// in step 3; as many as the FAT32 path's reserved sectors, so the same marks
/// go.
const HEAD: u64 = 32;
/// The FAT16 end-of-chain mark, which entry 1 holds.
const END: u16 = 0xFFFF;

/// A FAT16 volume's layout. All sizes are in sectors of `sector_size` bytes;
/// the reserved sectors are [`RESERVED`] and the root's entries
/// [`ROOT_ENTRIES`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub sector_size: u32,
    /// Sectors in the volume.
    pub sectors: u32,
    pub sectors_per_cluster: u32,
    /// Sectors in each FAT.
    pub fat_sectors: u32,
    /// Sectors of the root directory: [`ROOT_ENTRIES`] of 32 bytes.
    pub root_sectors: u32,
    /// Data clusters, numbered 2 to `clusters + 1`.
    pub clusters: u32,
}

impl Layout {
    /// The layout of `sectors` sectors of `sector_size` bytes (512 or 4096)
    /// with clusters of `sectors_per_cluster` sectors, the FATs sized by
    /// fatgen103's formula (one sector more where that is short). A cluster
    /// size that is not a power of two of at most 32 KiB is
    /// [`Error::Overflow`]; under 4,087 clusters ([`MIN_CLUSTERS`]) is
    /// [`Error::TooSmall`], over 65,524 [`Error::UseFat32`], and over 2^32 - 1
    /// sectors [`Error::TooLarge`].
    pub fn new(
        sector_size: usize,
        sectors: u64,
        sectors_per_cluster: u32,
    ) -> Result<Layout, Error> {
        if sector_size != 512 && sector_size != 4096 {
            return Err(Error::BadSectorSize);
        }
        let total = u32::try_from(sectors).map_err(|_| Error::TooLarge)?;
        let ss = sector_size as u64;
        let spc = u64::from(sectors_per_cluster);
        if !sectors_per_cluster.is_power_of_two() || spc * ss > MAX_CLUSTER_BYTES {
            return Err(Error::Overflow);
        }
        // fatgen103: RootDirSectors = (RootEntCnt * 32 + BytsPerSec - 1) / BytsPerSec.
        let root = (u64::from(ROOT_ENTRIES) * 32).div_ceil(ss);
        // TmpVal1 = DskSize - (ResvdSecCnt + RootDirSectors).
        let space = u64::from(total)
            .checked_sub(u64::from(RESERVED) + root)
            .ok_or(Error::TooSmall)?;
        // TmpVal2 = 256 * SecPerClus + NumFATs, with 256 the entries in a
        // 512-byte sector: sector_size / 2 for any size.
        let entries = ss / 2;
        let per = entries * spc + u64::from(FATS);
        let mut fat = space.div_ceil(per);
        // DataSec / SecPerClus, as the specification counts clusters.
        let count = |fat: u64| -> Option<u64> {
            let data = space.checked_sub(u64::from(FATS).checked_mul(fat)?)?;
            Some(data / spc)
        };
        // The formula leaves out entries 0 and 1: make the FAT hold them too.
        while count(fat).is_none_or(|n| n + 2 > fat * entries) {
            fat += 1;
            if fat > space {
                return Err(Error::TooSmall);
            }
        }
        let clusters = count(fat).ok_or(Error::TooSmall)?;
        if clusters < u64::from(MIN_CLUSTERS) {
            return Err(Error::TooSmall);
        }
        if clusters > u64::from(MAX_CLUSTERS) {
            return Err(Error::UseFat32);
        }
        // BPB_FATSz16 is 16 bits (65,524 clusters need 256 sectors of 512).
        let fat_sectors = u16::try_from(fat).map_err(|_| Error::Overflow)?;
        Ok(Layout {
            sector_size: sector_size as u32,
            sectors: total,
            sectors_per_cluster,
            fat_sectors: u32::from(fat_sectors),
            root_sectors: root as u32,
            clusters: clusters as u32,
        })
    }

    /// The first sector of FAT copy `copy`.
    pub fn fat_start(&self, copy: u32) -> u64 {
        u64::from(RESERVED) + u64::from(copy) * u64::from(self.fat_sectors)
    }

    /// The first sector of the root directory, after both FATs.
    pub fn root_start(&self) -> u64 {
        self.fat_start(FATS)
    }

    /// The first sector of the data area (cluster 2), after the root.
    pub fn data_start(&self) -> u64 {
        self.root_start() + u64::from(self.root_sectors)
    }
}

/// The cluster size in bytes fatgen103's FAT16 table gives a volume of `units`
/// 512-byte sectors: too small for it, or one FAT32 alone fits, by name.
fn table(units: u64) -> Result<u64, Error> {
    match units {
        0..=8_400 => Err(Error::TooSmall),
        8_401..=32_680 => Ok(1024),
        32_681..=262_144 => Ok(2048),
        262_145..=524_288 => Ok(4096),
        524_289..=1_048_576 => Ok(8192),
        1_048_577..=2_097_152 => Ok(16_384),
        2_097_153..=4_194_304 => Ok(32_768),
        _ => Err(Error::UseFat32),
    }
}

/// The FAT16 layout of a partition of `sectors` sectors of `sector_size` bytes
/// (512 or 4096): the cluster size from Microsoft's table, never less than a
/// sector. See the module's docs for what is refused.
pub fn plan(sector_size: usize, sectors: u64) -> Result<Layout, Error> {
    if sector_size != 512 && sector_size != 4096 {
        return Err(Error::BadSectorSize);
    }
    if sectors > u64::from(u32::MAX) {
        return Err(Error::TooLarge);
    }
    // The size in 512-byte units, which the table is written in.
    let units = sectors * (sector_size as u64 / 512);
    let bytes = table(units)?;
    let spc = (bytes / sector_size as u64).max(1);
    Layout::new(sector_size, sectors, spc as u32)
}

/// What the caller decides about a FAT16 volume. There is no `align_data`:
/// fatgen103 fixes the reserved sectors at one and the root at 512 entries, so
/// the data area starts where they put it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options<'a> {
    /// The volume serial number (BS_VolID).
    pub serial: u32,
    /// The volume label, as [`crate::Options::label`]: up to 11 bytes of
    /// upper-case letters, digits, space and ``!#$%&'()-@^_`{}~``, not
    /// starting with a space. `None` (or empty) is `NO NAME    `.
    pub label: Option<&'a str>,
    /// The partition's first sector on its disk (BPB_HiddSec).
    pub hidden: u32,
}

/// The boot sector, in `s` (one sector, zeroed before), at fatgen103's offsets.
fn boot_sector(s: &mut [u8], l: &Layout, o: &Options<'_>, label: &[u8; 11]) {
    s[..3].copy_from_slice(&[0xEB, 0x3C, 0x90]);
    s[3..11].copy_from_slice(b"MSWIN4.1");
    put_u16(s, 11, l.sector_size as u16);
    s[13] = l.sectors_per_cluster as u8;
    put_u16(s, 14, RESERVED as u16);
    s[16] = FATS as u8;
    put_u16(s, 17, ROOT_ENTRIES as u16);
    // BPB_TotSec16 when the count fits in it, else BPB_TotSec32.
    match u16::try_from(l.sectors) {
        Ok(n) => put_u16(s, 19, n),
        Err(_) => put_u32(s, 32, l.sectors),
    }
    s[21] = 0xF8;
    put_u16(s, 22, l.fat_sectors as u16);
    put_u16(s, 24, 63);
    put_u16(s, 26, 255);
    put_u32(s, 28, o.hidden);
    s[36] = 0x80;
    // BS_Reserved1 (37) is 0.
    s[38] = 0x29;
    put_u32(s, 39, o.serial);
    s[43..54].copy_from_slice(label);
    s[54..62].copy_from_slice(b"FAT16   ");
    boot_code(s, 0x3E);
    sign(s);
}

/// Formats the whole of `dev` as FAT16: see the module's docs for the layout
/// and for what a power cut leaves. The device's sector size and size decide
/// the layout ([`plan`]); a label is checked, and a refusal of either is made
/// before any write. No write reaches past `dev.sectors()`.
pub fn format<D: BlockDev>(dev: &mut D, o: &Options<'_>) -> Result<Layout, Error> {
    let l = plan(dev.sector_size(), dev.sectors())?;
    // An empty label is none, as Windows has it.
    let label = o.label.filter(|l| !l.is_empty()).map(label11).transpose()?;
    if dev.sector_size() != l.sector_size as usize || dev.sectors() != u64::from(l.sectors) {
        return Err(Error::DeviceMismatch);
    }
    let ss = l.sector_size as usize;
    debug_assert!(ss <= MAX_SECTOR);
    let mut buf = [0u8; MAX_SECTOR];
    let end = u64::from(l.sectors);
    let put = |dev: &mut D, lba: u64, data: &[u8]| -> Result<(), Error> {
        // The one place that writes: never outside the volume.
        match lba < end {
            true => Ok(dev.write(lba, data)?),
            false => Err(Error::Overflow),
        }
    };

    // 1. The last sector's zeros, on their own and durable before sector 0's:
    //    NTFS keeps its backup boot sector there, which ntfs.sys mounts the
    //    volume by when sector 0 is not NTFS. No FAT12, FAT16, FAT32, exFAT
    //    or ext volume keeps anything it is found by there.
    put(dev, end - 1, &buf[..ss])?;
    dev.flush()?;

    // 2. The boot sector's zeros, on their own and durable before any other
    //    write but the last sector's: an older FAT12 or FAT16 volume's first
    //    FAT is in sectors 1 and up, and its boot sector must be gone before
    //    they change.
    put(dev, 0, &buf[..ss])?;
    dev.flush()?;

    // 3. The rest of the end of the partition and sectors 1 to 31 zeroed, then
    //    flushed, so that no FAT or root of step 4 lands beside a backup they
    //    remove.
    let tail = TAIL_BYTES / ss as u64;
    for lba in end.saturating_sub(tail)..end - 1 {
        put(dev, lba, &buf[..ss])?;
    }
    for lba in 1..HEAD {
        put(dev, lba, &buf[..ss])?;
    }
    dev.flush()?;

    // 4. Both FATs and the root directory.
    for copy in 0..FATS {
        let start = l.fat_start(copy);
        for n in 0..u64::from(l.fat_sectors) {
            buf[..ss].fill(0);
            if n == 0 {
                // Entry 0: the media byte with the other bits set. Entry 1: the
                // end mark, with the clean and no-error bits (15 and 14) set.
                put_u16(&mut buf, 0, 0xFF00 | 0xF8);
                put_u16(&mut buf, 2, END);
            }
            put(dev, start + n, &buf[..ss])?;
        }
    }
    let root = l.root_start();
    for n in 0..u64::from(l.root_sectors) {
        buf[..ss].fill(0);
        if let (0, Some(label)) = (n, &label) {
            // The volume label: an entry with attribute 0x08.
            buf[..11].copy_from_slice(label);
            buf[11] = 0x08;
        }
        put(dev, root + n, &buf[..ss])?;
    }
    dev.flush()?;

    // 5. The boot sector.
    buf[..ss].fill(0);
    boot_sector(&mut buf[..ss], &l, o, &label.unwrap_or(*b"NO NAME    "));
    put(dev, 0, &buf[..ss])?;
    dev.flush()?;
    Ok(l)
}
