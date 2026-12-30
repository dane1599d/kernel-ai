//! FAT12 and FAT16, read only (§6.4 H-3: SD cards and small sticks). The
//! boot sector's layout and how a volume's type follows from its cluster count
//! are here; the 12- and 16-bit entries of the FAT and the fixed-size root
//! directory are [`Volume`]'s, so a path is found by the code FAT32 uses, long
//! names included.
//!
//! The type is decided the way the FAT specification says: only by the number
//! of data clusters (fewer than 4085 is FAT12, fewer than 65525 FAT16, the
//! rest FAT32). The `FAT12   ` text in the boot sector and the entry width a
//! FAT claims are not read. A boot sector that has FAT12/FAT16 fields (a FAT
//! size in 16 bits, a root of fixed size) and a cluster count of FAT32, or the
//! FAT32 fields and the count of FAT12 or FAT16, contradicts itself and is
//! refused.
//!
//! Where it differs from FAT32:
//! - the root directory is `root_entries` entries in `root_sectors` sectors
//!   between the FATs and the data, and has no cluster (its "first cluster" is
//!   0, which no subdirectory may have);
//! - a FAT12 entry is 12 bits, so entry `n` is at byte `n + n / 2` of the FAT,
//!   in the low 12 bits of the two bytes there when `n` is even and the high 12
//!   when odd, and one that begins on a sector's last byte takes its second
//!   byte from the next sector;
//! - the marks are `0xFF8` and up (FAT12) or `0xFFF8` and up (FAT16) for the
//!   end of a chain, and `0xFF7` and `0xFFF7` for a bad cluster.
//!
//! Nothing is written to a FAT12 or FAT16 volume, or to anything mounted with
//! [`Volume::open_read_only`]: [`Volume::replace`] and [`Volume::reclaim`] are
//! [`Error::ReadOnly`], and the crash-safe write path stays FAT32's alone.

use crate::bpb::{FatKind, Geometry};
use crate::fat::Link;
use crate::volume::Volume;
use crate::{Disk, Error, SECTOR, u16_at};

/// Reads the boot sector of a FAT12 or FAT16 volume: the same checks as the
/// FAT32 ones, and the type from the count of clusters.
pub(crate) fn parse(s: &[u8; SECTOR], start: u64, room: u64) -> Result<Geometry, Error> {
    let bad = Error::NotFat32;
    if s[510] != 0x55 || s[511] != 0xAA {
        return Err(bad("no boot sector signature"));
    }
    if usize::from(u16_at(s, 11)) != SECTOR {
        return Err(bad("sectors are not 512 bytes"));
    }
    let sectors_per_cluster = u32::from(s[13]);
    if !sectors_per_cluster.is_power_of_two() {
        return Err(bad("sectors per cluster is not a power of two"));
    }
    let reserved_sectors = u32::from(u16_at(s, 14));
    if reserved_sectors == 0 {
        return Err(bad("no reserved sectors"));
    }
    let fats = u32::from(s[16]);
    if !(1..=2).contains(&fats) {
        return Err(bad("not one or two FATs"));
    }
    let root_entries = u32::from(u16_at(s, 17));
    if root_entries == 0 {
        return Err(bad("the root directory has no entries"));
    }
    let sectors = match u16_at(s, 19) {
        0 => crate::u32_at(s, 32),
        n => u32::from(n),
    };
    if sectors == 0 {
        return Err(bad("the volume has no sectors"));
    }
    if u64::from(sectors) > room {
        return Err(bad("the volume is larger than its partition"));
    }
    let fat_sectors = u32::from(u16_at(s, 22));
    if fat_sectors == 0 {
        return Err(bad("the FAT has no sectors"));
    }
    let root_sectors = (root_entries * 32).div_ceil(SECTOR as u32);
    let data_start = u64::from(reserved_sectors)
        + u64::from(fats) * u64::from(fat_sectors)
        + u64::from(root_sectors);
    if data_start >= u64::from(sectors) {
        return Err(bad("the FATs and the root directory fill the volume"));
    }
    let clusters = ((u64::from(sectors) - data_start) / u64::from(sectors_per_cluster)) as u32;
    let kind = match FatKind::from_clusters(clusters) {
        FatKind::Fat32 => return Err(bad("the cluster count is FAT32's, the fields FAT16's")),
        kind => kind,
    };
    let entries = u64::from(clusters) + 2;
    let need = match kind {
        FatKind::Fat12 => (entries * 3).div_ceil(2),
        _ => entries * 2,
    };
    if u64::from(fat_sectors) * (SECTOR as u64) < need {
        return Err(bad("the FAT is too small for the clusters"));
    }
    Ok(Geometry {
        start,
        sectors,
        sectors_per_cluster,
        reserved_sectors,
        fats,
        fat_sectors,
        root_cluster: 0,
        clusters,
        fs_info: None,
        first_fat: 0,
        used_fats: fats,
        kind,
        root_entries,
        root_sectors,
    })
}

impl<D: Disk> Volume<D> {
    /// The raw entry for `cluster` in FAT copy `copy` of a FAT12 or FAT16
    /// volume.
    fn legacy_entry(&mut self, copy: u32, cluster: u32) -> Result<u32, Error> {
        let g = self.geometry;
        let off = match g.kind {
            FatKind::Fat12 => cluster + cluster / 2,
            _ => cluster * 2,
        };
        let (index, at) = (off / SECTOR as u32, off as usize % SECTOR);
        let wide = g.kind == FatKind::Fat12 && at == SECTOR - 1;
        if index + u32::from(wide) >= g.fat_sectors {
            return Err(Error::Corrupt("a FAT entry runs past the FAT"));
        }
        let lba = g.start + u64::from(g.reserved_sectors + copy * g.fat_sectors + index);
        let first = *self.sector(lba)?;
        let second = if wide {
            // The entry's second byte is the first of the next sector.
            self.sector(lba + 1)?[0]
        } else {
            first.get(at + 1).copied().unwrap_or(0)
        };
        let word = u32::from(first[at]) | u32::from(second) << 8;
        Ok(match g.kind {
            FatKind::Fat12 if cluster.is_multiple_of(2) => word & 0xFFF,
            FatKind::Fat12 => word >> 4,
            _ => word,
        })
    }

    /// What the FAT12 or FAT16 entry of `cluster` says about it.
    pub(crate) fn legacy_link(&mut self, copy: u32, cluster: u32) -> Result<Link, Error> {
        let raw = self.legacy_entry(copy, cluster)?;
        let (bad, end) = match self.geometry.kind {
            FatKind::Fat12 => (0xFF7, 0xFF8),
            _ => (0xFFF7, 0xFFF8),
        };
        match raw {
            0 => Ok(Link::Free),
            n if n == bad => Err(Error::Corrupt("a chain reaches a bad cluster")),
            n if n >= end => Ok(Link::End),
            n if (2..=self.geometry.last_cluster()).contains(&n) => Ok(Link::Next(n)),
            _ => Err(Error::Corrupt("a chain leaves the volume")),
        }
    }
}
