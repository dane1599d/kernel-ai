//! The coarse kind of a partition from its type byte.

/// What a type byte says the partition holds, coarsely.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Fat12,
    Fat16,
    Fat32,
    /// 0x07: exFAT or NTFS (or HPFS); the boot sector tells which.
    ExFatOrNtfs,
    /// 0x82 (swap), 0x83, 0x8E (LVM), 0xFD (RAID).
    Linux,
    /// 0xEF.
    EfiSystem,
    Other,
}

/// The kind a type byte names.
pub fn kind_of(ptype: u8) -> Kind {
    match ptype {
        0x01 => Kind::Fat12,
        0x04 | 0x06 | 0x0E => Kind::Fat16,
        0x0B | 0x0C => Kind::Fat32,
        0x07 => Kind::ExFatOrNtfs,
        0x82 | 0x83 | 0x8E | 0xFD => Kind::Linux,
        0xEF => Kind::EfiSystem,
        _ => Kind::Other,
    }
}

/// The extended partition types: CHS, LBA and Linux.
pub(crate) fn is_extended(ptype: u8) -> bool {
    matches!(ptype, 0x05 | 0x0F | 0x85)
}
