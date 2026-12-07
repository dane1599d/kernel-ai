//! Confirming a partition's kind from its first sector (a boot sector).

use crate::{Kind, Partition, kind_of};

/// What the boot sector is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    Fat12,
    Fat16,
    Fat32,
    ExFat,
    Ntfs,
}

/// Why a boot sector that should hold a file system does not read as one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BpbFault {
    /// No 0x55AA at 510.
    Signature,
    /// Bytes per sector are not the disk's logical sector size.
    SectorSize,
    /// Sectors per cluster is zero or not a power of two.
    ClusterSize,
    /// No reserved sectors, or no FAT, or more than two.
    Layout,
    /// A FAT that is zero sectors, or a root directory the kind does not allow.
    FatSize,
    /// More sectors than the partition has.
    TooBig,
    /// Neither FAT, exFAT nor NTFS.
    Unknown,
}

/// The answer of [`probe`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    /// The boot sector is what the type byte says.
    Confirmed(Found),
    /// The boot sector is a valid one, of another kind than the type byte.
    Mismatch { claimed: Kind, found: Found },
    /// The boot sector is not valid for the kind the type byte names.
    Invalid(BpbFault),
    /// Nothing to check: Linux and other kinds have no boot sector to read.
    Unchecked,
}

fn u16_at(s: &[u8], o: usize) -> u32 {
    u32::from(u16::from_le_bytes([s[o], s[o + 1]]))
}

fn u32_at(s: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([s[o], s[o + 1], s[o + 2], s[o + 3]])
}

fn u64_at(s: &[u8], o: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&s[o..o + 8]);
    u64::from_le_bytes(a)
}

/// Reads `s`, the first `sector_size` octets of `p`, as the boot sector of a
/// file system and compares it with what `p`'s type byte says.
pub fn probe(p: &Partition, s: &[u8], sector_size: usize) -> Probe {
    let claimed = kind_of(p.ptype);
    if !matches!(
        claimed,
        Kind::Fat12 | Kind::Fat16 | Kind::Fat32 | Kind::ExFatOrNtfs | Kind::EfiSystem
    ) {
        return Probe::Unchecked;
    }
    if s.len() != sector_size || s.len() < 512 {
        return Probe::Invalid(BpbFault::Signature);
    }
    if s[510] != 0x55 || s[511] != 0xAA {
        return Probe::Invalid(BpbFault::Signature);
    }
    let found = if &s[3..11] == b"EXFAT   " {
        exfat(p, s, sector_size)
    } else if &s[3..11] == b"NTFS    " {
        ntfs(p, s, sector_size)
    } else {
        fat(p, s, sector_size)
    };
    let found = match found {
        Ok(f) => f,
        Err(e) => return Probe::Invalid(e),
    };
    let ok = match claimed {
        Kind::Fat12 => found == Found::Fat12,
        Kind::Fat16 => found == Found::Fat16,
        Kind::Fat32 => found == Found::Fat32,
        Kind::ExFatOrNtfs => matches!(found, Found::ExFat | Found::Ntfs),
        _ => matches!(found, Found::Fat12 | Found::Fat16 | Found::Fat32),
    };
    if ok {
        Probe::Confirmed(found)
    } else {
        Probe::Mismatch { claimed, found }
    }
}

fn exfat(p: &Partition, s: &[u8], ss: usize) -> Result<Found, BpbFault> {
    if s[11..64].iter().any(|&b| b != 0) {
        return Err(BpbFault::Layout);
    }
    if 1usize.checked_shl(u32::from(s[108])) != Some(ss) {
        return Err(BpbFault::SectorSize);
    }
    if u64_at(s, 72) > p.sectors {
        return Err(BpbFault::TooBig);
    }
    Ok(Found::ExFat)
}

fn ntfs(p: &Partition, s: &[u8], ss: usize) -> Result<Found, BpbFault> {
    if u16_at(s, 11) as usize != ss {
        return Err(BpbFault::SectorSize);
    }
    // Sectors per cluster: a power of two to 0x80, or (0xF4 to 0xFF) the
    // negative exponent Windows writes for clusters over 64 KiB.
    if !(s[13].is_power_of_two() || s[13] >= 0xF4) {
        return Err(BpbFault::ClusterSize);
    }
    if u64_at(s, 40) > p.sectors {
        return Err(BpbFault::TooBig);
    }
    Ok(Found::Ntfs)
}

fn fat(p: &Partition, s: &[u8], ss: usize) -> Result<Found, BpbFault> {
    if u16_at(s, 11) as usize != ss {
        return Err(BpbFault::SectorSize);
    }
    let spc = u32::from(s[13]);
    if !spc.is_power_of_two() {
        return Err(BpbFault::ClusterSize);
    }
    let (reserved, fats, root_entries) = (u16_at(s, 14), u32::from(s[16]), u16_at(s, 17));
    if reserved == 0 || !(1..=2).contains(&fats) {
        return Err(BpbFault::Layout);
    }
    let total = match u16_at(s, 19) {
        0 => u32_at(s, 32),
        n => n,
    };
    let fat_size = match u16_at(s, 22) {
        0 => u32_at(s, 36),
        n => n,
    };
    if total == 0 || fat_size == 0 {
        return Err(BpbFault::FatSize);
    }
    if u64::from(total) > p.sectors {
        return Err(BpbFault::TooBig);
    }
    let root_sectors = (root_entries * 32).div_ceil(ss as u32);
    let meta =
        u64::from(reserved) + u64::from(fats) * u64::from(fat_size) + u64::from(root_sectors);
    let Some(data) = u64::from(total).checked_sub(meta) else {
        return Err(BpbFault::Layout);
    };
    let clusters = data / u64::from(spc);
    let is32 = u16_at(s, 22) == 0;
    // FAT32 keeps its root in a cluster chain and has no fixed root directory;
    // FAT12/16 are the reverse.
    if is32 != (root_entries == 0) {
        return Err(BpbFault::FatSize);
    }
    Ok(match clusters {
        _ if is32 => Found::Fat32,
        0..=4084 => Found::Fat12,
        _ => Found::Fat16,
    })
}
