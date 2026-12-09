//! The layout of a FAT32 volume: cluster size by Microsoft's table, the size of
//! each FAT by its formula, and the checks that make every number fit the boot
//! sector.

use crate::Error;

/// Reserved sectors (fatgen103 recommends 32 for FAT32).
pub const RESERVED: u32 = 32;
/// FAT copies.
pub const FATS: u32 = 2;
/// FAT32's fewest clusters: fatgen103 makes 65,525 FAT32, but FatFs counts
/// 65,525 and under as FAT16 (its `MAX_FAT16`, 0xFFF5), so a volume with
/// fewer than 65,526 is refused.
pub const MIN_CLUSTERS: u64 = 65_526;
/// The highest cluster number FAT32 allows is `0x0FFF_FFF6`: there are at most
/// this many clusters, numbered from 2.
pub const MAX_CLUSTERS: u64 = 0x0FFF_FFF5;

/// A volume's layout. All sizes are in sectors of `sector_size` bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub sector_size: u32,
    /// Sectors in the volume.
    pub sectors: u32,
    pub sectors_per_cluster: u32,
    pub reserved: u32,
    pub fat_sectors: u32,
    /// Data clusters, numbered 2 to `clusters + 1`.
    pub clusters: u32,
}

impl Layout {
    /// The layout of `sectors` sectors of `sector_size` bytes with clusters of
    /// `sectors_per_cluster` sectors and `reserved` reserved sectors, the FATs
    /// sized by the specification's formula (and made larger if that is not
    /// enough for the clusters). Anything that does not fit, a cluster size that
    /// is not a power of two of at most 64 KiB, or a FAT32 volume with too few
    /// or too many clusters, is an error.
    pub fn new(
        sector_size: usize,
        sectors: u64,
        sectors_per_cluster: u32,
        reserved: u32,
    ) -> Result<Layout, Error> {
        if sector_size != 512 && sector_size != 4096 {
            return Err(Error::BadSectorSize);
        }
        let total = u32::try_from(sectors).map_err(|_| Error::TooLarge)?;
        if !sectors_per_cluster.is_power_of_two()
            || u64::from(sectors_per_cluster) * sector_size as u64 > 1 << 16
        {
            return Err(Error::Overflow);
        }
        if reserved == 0 || reserved > u32::from(u16::MAX) {
            return Err(Error::Overflow);
        }
        let ss = sector_size as u64;
        let spc = u64::from(sectors_per_cluster);
        let space = u64::from(total)
            .checked_sub(u64::from(reserved))
            .ok_or(Error::TooSmall)?;
        // fatgen103: TmpVal2 = (256 * SecPerClus + NumFATs) / 2 for 512-byte
        // sectors, halved again for FAT32; with sector size ss, 256 is ss / 2.
        let per = (ss / 2 * spc + u64::from(FATS)) / 2;
        let mut fat = space.div_ceil(per);
        // The formula is slightly generous; make sure it is enough, always.
        let entries = ss / 4;
        let count = |fat: u64| -> Option<u64> {
            let data = space.checked_sub(u64::from(FATS).checked_mul(fat)?)?;
            Some(data / spc)
        };
        while count(fat).is_none_or(|n| n + 2 > fat * entries) {
            fat += 1;
            if fat > u64::from(u32::MAX) || fat > space {
                return Err(Error::TooSmall);
            }
        }
        let fat_sectors = u32::try_from(fat).map_err(|_| Error::Overflow)?;
        let clusters = count(fat).ok_or(Error::TooSmall)?;
        if clusters < MIN_CLUSTERS {
            return Err(Error::TooSmall);
        }
        if clusters > MAX_CLUSTERS {
            return Err(Error::TooLarge);
        }
        Ok(Layout {
            sector_size: sector_size as u32,
            sectors: total,
            sectors_per_cluster,
            reserved,
            fat_sectors,
            clusters: clusters as u32,
        })
    }

    /// The first sector of the data area (cluster 2).
    pub fn data_start(&self) -> u64 {
        u64::from(self.reserved) + u64::from(FATS) * u64::from(self.fat_sectors)
    }

    /// The first sector of FAT copy `copy`.
    pub fn fat_start(&self, copy: u32) -> u64 {
        u64::from(self.reserved) + u64::from(copy) * u64::from(self.fat_sectors)
    }
}

/// The cluster size in bytes fatgen103's table gives for FAT32 a volume of
/// `units` 512-byte sectors, or `None` for one that is too small for it.
fn table(units: u64) -> Option<u64> {
    match units {
        0..=66_600 => None,
        66_601..=532_480 => Some(512),
        532_481..=16_777_216 => Some(4096),
        16_777_217..=33_554_432 => Some(8192),
        33_554_433..=67_108_864 => Some(16_384),
        _ => Some(32_768),
    }
}

/// The layout of a partition of `sectors` sectors of `sector_size` bytes (512
/// or 4096): the cluster size from Microsoft's table, never less than a sector.
pub fn plan(sector_size: usize, sectors: u64) -> Result<Layout, Error> {
    if sector_size != 512 && sector_size != 4096 {
        return Err(Error::BadSectorSize);
    }
    if sectors > u64::from(u32::MAX) {
        return Err(Error::TooLarge);
    }
    // The size in 512-byte units, which the table is written in.
    let units = sectors * (sector_size as u64 / 512);
    let bytes = table(units).ok_or(Error::TooSmall)?;
    let spc = (bytes / sector_size as u64).max(1);
    Layout::new(sector_size, sectors, spc as u32, RESERVED)
}

/// [`plan`], with the reserved sectors rounded up so that the data area starts
/// on a multiple of `max(cluster size, 4 KiB)` counted from the start of the
/// disk, `hidden` sectors before the partition: clusters then do not straddle
/// the flash pages of a stick. Because the FATs' size depends on the reserved
/// count, the count is searched for (32 and up, at most a few hundred tries);
/// `reserved` is then 32 or more (often 32 itself) and the boot sector says so. `hidden` is the
/// partition's first sector.
pub fn plan_aligned(sector_size: usize, sectors: u64, hidden: u32) -> Result<Layout, Error> {
    let base = plan(sector_size, sectors)?;
    let align =
        (u64::from(base.sectors_per_cluster) * sector_size as u64).max(4096) / sector_size as u64;
    for extra in 0..1024u32 {
        let l = Layout::new(
            sector_size,
            sectors,
            base.sectors_per_cluster,
            RESERVED + extra,
        )?;
        if (u64::from(hidden) + l.data_start()) % align == 0 {
            return Ok(l);
        }
    }
    Err(Error::Overflow)
}
