//! GPT, read and written without the standard library (ADR 0004 §5, ADR 0008 §1):
//! the kernel finds `kai-data` and `kai-cache` by partition type GUID, and xtask
//! lays out disks with the same code. Grown from `xtask/src/image/gpt.rs`.
//!
//! The reader trusts nothing on the disk: every header and entry array is checked
//! (signature, sizes, CRC-32s, LBAs inside the disk, partitions inside the usable
//! range and not overlapping) before any of it is used, and a bad primary header
//! falls back to the backup at the disk's last sector. A table read from the
//! primary says whether its backup copy is whole too ([`Table::backup_ok`]).
//!
//! An [`Editor`] (`edit.rs`) changes a table read here in memory and writes it
//! back through the same writer.

#![no_std]

extern crate alloc;

mod edit;
#[cfg(test)]
mod tests;

pub use edit::{Add, Allow, EditError, Editor, Extent, Place};

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// The sector size of every disk unless [`Disk::sector_size`] says otherwise,
/// and the only one the constants below are for.
pub const SECTOR: usize = 512;
/// The largest sector size read or written: 4 KiB, as 4Kn disks have.
pub const MAX_SECTOR: usize = 4096;

/// A GUID as GPT stores it: the first three fields little-endian.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Guid(pub [u8; 16]);

/// The EFI system partition's type, C12A7328-F81F-11D2-BA4B-00A0C93EC93B.
pub const ESP_TYPE: Guid = Guid([
    0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B,
]);
/// `kai-data`'s type, `gpt::guid("kai-data partition type")` (ADR 0008 §1):
/// ED4A5DB6-8A45-4B43-A62C-43439C248FAC.
pub const KAI_DATA_TYPE: Guid = Guid([
    0xB6, 0x5D, 0x4A, 0xED, 0x45, 0x8A, 0x43, 0x4B, 0xA6, 0x2C, 0x43, 0x43, 0x9C, 0x24, 0x8F, 0xAC,
]);
/// `kai-cache`'s type, `gpt::guid("kai-cache partition type")`: a rebuildable
/// cache that holds no user data (the model lane's KV cache, S10-3):
/// 6CE7E9CF-03EF-4788-A942-7709C27665C2.
pub const KAI_CACHE_TYPE: Guid = Guid([
    0xCF, 0xE9, 0xE7, 0x6C, 0xEF, 0x03, 0x88, 0x47, 0xA9, 0x42, 0x77, 0x09, 0xC2, 0x76, 0x65, 0xC2,
]);

/// The slots' types (ADR 0008 §1), `gpt::guid("kai-r partition type")` and so
/// on: recovery, then the two system slots.
pub const KAI_R_TYPE: Guid = Guid([
    0x8C, 0x26, 0xC2, 0xB9, 0xA5, 0x17, 0xAF, 0x4F, 0xBC, 0xCB, 0x93, 0xB2, 0xFB, 0x9B, 0x83, 0x46,
]);
pub const KAI_A_TYPE: Guid = Guid([
    0x80, 0xFC, 0x0E, 0x56, 0xF3, 0xCF, 0x87, 0x45, 0xB5, 0x63, 0x7B, 0xA5, 0xC7, 0xC1, 0x87, 0xCA,
]);
pub const KAI_B_TYPE: Guid = Guid([
    0xCF, 0xCE, 0x90, 0x7B, 0x49, 0x86, 0x2E, 0x45, 0xA7, 0xD4, 0x43, 0xF3, 0x8F, 0xAD, 0xD5, 0x61,
]);

/// Entries in the array this crate writes, and at most this many are read.
pub const ENTRIES: u32 = 128;
pub const ENTRY_BYTES: u32 = 128;
/// Sectors the written entry array takes, on a disk of 512-byte sectors.
pub const ENTRY_SECTORS: u64 = entry_sectors(SECTOR);
/// The first usable LBA of a disk of 512-byte sectors this crate writes.
pub const FIRST_USABLE: u64 = first_usable(SECTOR);

/// Sectors of `sector` bytes the written entry array takes: 32 of 512 bytes,
/// 4 of 4 KiB.
pub const fn entry_sectors(sector: usize) -> u64 {
    (ENTRIES * ENTRY_BYTES) as u64 / sector as u64
}

/// The first usable LBA of a disk of `sector`-byte sectors this crate writes.
pub const fn first_usable(sector: usize) -> u64 {
    2 + entry_sectors(sector)
}

/// Whether diskmap reads and writes disks of `sector`-byte sectors.
pub const fn sector_ok(sector: usize) -> bool {
    sector == SECTOR || sector == MAX_SECTOR
}
/// Longest entry array read, in bytes.
const MAX_ARRAY: u64 = 64 * 1024;
const HEADER_BYTES: u32 = 92;
/// UTF-16 units in a partition name.
const NAME_UNITS: usize = 36;

/// The IEEE CRC-32 GPT uses.
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

/// One partition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Partition {
    /// Its entry's place in the array, from 0: what `/dev/sdaN` and GRUB's
    /// `(,gptN)` count from 1, as a firmware device path's `HD(N, ...)` does.
    pub index: u32,
    pub kind: Guid,
    pub guid: Guid,
    /// First and last LBA, inclusive.
    pub first: u64,
    pub last: u64,
    /// The entry's attribute bits (bytes 48..56): bit 0 platform required,
    /// bit 2 legacy BIOS bootable, bits 48..63 the type's own (a ChromeOS
    /// kernel's priority, tries and success; Windows' read-only and hidden).
    pub attributes: u64,
    pub name: String,
}

impl Partition {
    pub fn sectors(&self) -> u64 {
        self.last - self.first + 1
    }
}

/// A disk's partition table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Table {
    pub disk_guid: Guid,
    pub first_usable: u64,
    pub last_usable: u64,
    /// The header's AlternateLBA, where it says the other copy's header is:
    /// the backup's for a primary, 1 for a backup. The reader falls back on
    /// the backup at the disk's last LBA, not here; it reads the one a
    /// primary names here only for [`Table::backup_ok`].
    pub alternate: u64,
    /// The header's PartitionEntryLBA, the number of entries and each one's
    /// size in bytes: diskmap writes 2 (just before the header for the
    /// backup), 128 and 128.
    pub entries_at: u64,
    pub entries: u32,
    pub entry_bytes: u32,
    /// In entry order.
    pub partitions: Vec<Partition>,
    /// The primary header or its array was bad and the backup was read.
    pub from_backup: bool,
    /// The backup copy is whole and holds this table. For a table read from
    /// the primary: the backup its AlternateLBA names (past the usable range,
    /// inside the disk) read, header and array, as a primary is read, and has
    /// the same disk GUID, usable range, entry count and size, entries and
    /// array CRC, its array in the spec's window (after the usable range and
    /// ending before its own header), and LBA 1 as its own AlternateLBA. Not
    /// when that backup cannot be read, is not a GPT copy or is another
    /// table's: its sectors may be another system's now
    /// (an md superblock, swap pages), and a write puts the backup back over
    /// them. Always, for a table read from the backup. On a disk grown since
    /// the table was written, the backup checked is the one at the old end.
    pub backup_ok: bool,
}

impl Table {
    /// The first partition of type `kind`.
    pub fn find(&self, kind: Guid) -> Option<&Partition> {
        self.partitions.iter().find(|p| p.kind == kind)
    }
}

/// Why a disk's table cannot be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The disk could not be read.
    Read,
    /// Too small to hold a GPT.
    Small,
    /// Neither header is a valid GPT header.
    NoTable,
    /// A header is valid but its partitions are not.
    BadPartitions,
    /// A layout to write does not fit the disk or overlaps itself.
    BadLayout,
    /// The disk's sectors are neither 512 bytes nor 4 KiB.
    SectorSize,
}

/// Reads sectors of a disk.
pub trait Disk {
    /// Size in sectors of [`Disk::sector_size`] bytes.
    fn sectors(&self) -> u64;
    /// Fills `out`, whole sectors, from `lba`.
    fn read(&mut self, lba: u64, out: &mut [u8]) -> Result<(), Error>;
    /// The bytes in one sector, one LBA: 512, or 4096 on a 4Kn disk.
    fn sector_size(&self) -> usize {
        SECTOR
    }
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from(u32_at(b, at)) | (u64::from(u32_at(b, at + 4)) << 32)
}

fn guid_at(b: &[u8], at: usize) -> Guid {
    let mut g = [0u8; 16];
    g.copy_from_slice(&b[at..at + 16]);
    Guid(g)
}

/// A header's fields, checked against itself and the disk.
struct Header {
    alternate: u64,
    first_usable: u64,
    last_usable: u64,
    disk_guid: Guid,
    entries_at: u64,
    entries: u32,
    entry_bytes: u32,
    entries_crc: u32,
}

fn header(sector: &[u8], at: u64, sectors: u64) -> Option<Header> {
    if &sector[..8] != b"EFI PART" || u32_at(sector, 8) != 0x0001_0000 {
        return None;
    }
    let size = u32_at(sector, 12);
    if !(HEADER_BYTES..=sector.len() as u32).contains(&size) {
        return None;
    }
    let mut copy = [0u8; MAX_SECTOR];
    copy[..size as usize].copy_from_slice(&sector[..size as usize]);
    copy[16..20].fill(0);
    if crc32(&copy[..size as usize]) != u32_at(sector, 16) || u64_at(sector, 24) != at {
        return None;
    }
    let h = Header {
        alternate: u64_at(sector, 32),
        first_usable: u64_at(sector, 40),
        last_usable: u64_at(sector, 48),
        disk_guid: guid_at(sector, 56),
        entries_at: u64_at(sector, 72),
        entries: u32_at(sector, 80),
        entry_bytes: u32_at(sector, 84),
        entries_crc: u32_at(sector, 88),
    };
    let array = u64::from(h.entries) * u64::from(h.entry_bytes);
    let array_sectors = array.div_ceil(sector.len() as u64);
    // The other copy, where [`read`] looks for it, with an array the size of
    // this one's (UEFI keeps the two alike): the backup's header at the last
    // LBA and its array just before, or the primary's header at 1 and its array
    // after. Writes to a partition over it would spoil the fallback.
    let (other_first, other_last) = match at {
        1 => (sectors.saturating_sub(1 + array_sectors), sectors - 1),
        _ => (1, 1 + array_sectors),
    };
    let sane = h.entry_bytes >= 128
        && h.entry_bytes.is_power_of_two()
        && h.entry_bytes <= 4096
        && h.entries > 0
        && array <= MAX_ARRAY
        && h.first_usable >= 2
        && h.first_usable <= h.last_usable
        && h.last_usable < sectors - 1
        && h.entries_at >= 2
        && h.entries_at.checked_add(array_sectors).is_some_and(|end| end < sectors)
        // The array lies outside the usable range.
        && (h.entries_at + array_sectors <= h.first_usable || h.entries_at > h.last_usable)
        // So does the other copy.
        && (other_last < h.first_usable || other_first > h.last_usable);
    sane.then_some(h)
}

fn name(entry: &[u8]) -> String {
    let units = entry[56..56 + 2 * NAME_UNITS]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|u| u16::from_le_bytes(*u))
        .take_while(|&u| u != 0);
    char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

fn partitions(h: &Header, array: &[u8]) -> Result<Vec<Partition>, Error> {
    let mut out: Vec<Partition> = Vec::new();
    // At most `MAX_ARRAY / 128` entries, so an index fits a `u32`.
    for (index, entry) in (0u32..).zip(array.chunks_exact(h.entry_bytes as usize)) {
        let kind = guid_at(entry, 0);
        if kind == Guid::default() {
            continue;
        }
        let (first, last) = (u64_at(entry, 32), u64_at(entry, 40));
        if first > last || first < h.first_usable || last > h.last_usable {
            return Err(Error::BadPartitions);
        }
        if out.iter().any(|p| first <= p.last && p.first <= last) {
            return Err(Error::BadPartitions);
        }
        out.push(Partition {
            index,
            kind,
            guid: guid_at(entry, 16),
            first,
            last,
            attributes: u64_at(entry, 48),
            name: name(entry),
        });
    }
    Ok(out)
}

/// The copy whose header is at `at`, and its array's CRC-32.
fn read_table(
    disk: &mut dyn Disk,
    at: u64,
    sectors: u64,
    size: usize,
) -> Result<(Table, u32), Error> {
    let mut buf = [0u8; MAX_SECTOR];
    let sector = &mut buf[..size];
    disk.read(at, sector)?;
    let h = header(sector, at, sectors).ok_or(Error::NoTable)?;
    let bytes = (u64::from(h.entries) * u64::from(h.entry_bytes)) as usize;
    let mut array = vec![0u8; bytes.next_multiple_of(size)];
    disk.read(h.entries_at, &mut array)?;
    array.truncate(bytes);
    if crc32(&array) != h.entries_crc {
        return Err(Error::NoTable);
    }
    let table = Table {
        disk_guid: h.disk_guid,
        first_usable: h.first_usable,
        last_usable: h.last_usable,
        alternate: h.alternate,
        entries_at: h.entries_at,
        entries: h.entries,
        entry_bytes: h.entry_bytes,
        partitions: partitions(&h, &array)?,
        from_backup: at != 1,
        // A primary's backup is checked by `read`.
        backup_ok: at != 1,
    };
    Ok((table, h.entries_crc))
}

/// Whether the backup the primary `t` names reads whole and holds the same
/// table ([`Table::backup_ok`]); `crc` is the primary array's CRC-32.
fn backup_holds(disk: &mut dyn Disk, t: &Table, crc: u32, sectors: u64, size: usize) -> bool {
    let at = t.alternate;
    if at <= t.last_usable || at >= sectors {
        return false;
    }
    read_table(disk, at, sectors, size).is_ok_and(|(b, backup_crc)| {
        backup_crc == crc
            && b.alternate == 1
            && b.disk_guid == t.disk_guid
            && (b.first_usable, b.last_usable) == (t.first_usable, t.last_usable)
            // Its array inside the spec's window, after the usable range and
            // ending before the backup header, as UEFI 5.3.2 has it (review
            // r443); one read elsewhere (the primary's, at LBA 2) leaves the
            // sectors a write covers unread (review rc299). A write puts it
            // right after the range, which is the window's only place on any
            // disk the editor takes (`Layout` refuses the rest), so a gap
            // after the range is not bad here. Neither sum can overflow: the
            // range is below the disk's last LBA, the array is under
            // 2^44 bytes and the header's LBA is a disk's.
            && b.entries_at > t.last_usable
            && b.entries_at
                + (u64::from(t.entries) * u64::from(t.entry_bytes)).div_ceil(size as u64)
                <= at
            && (b.entries, b.entry_bytes) == (t.entries, t.entry_bytes)
            && b.partitions == t.partitions
    })
}

/// Reads a disk's partition table: the primary, or else the backup. LBAs are
/// the disk's, in sectors of [`Disk::sector_size`] bytes. A primary's backup
/// is read too, and says only whether it is whole ([`Table::backup_ok`]).
pub fn read(disk: &mut dyn Disk) -> Result<Table, Error> {
    let sectors = disk.sectors();
    let size = disk.sector_size();
    if !sector_ok(size) {
        return Err(Error::SectorSize);
    }
    if sectors < 2 * (1 + entry_sectors(size)) + 2 {
        return Err(Error::Small);
    }
    match read_table(disk, 1, sectors, size) {
        Ok((mut table, crc)) => {
            table.backup_ok = backup_holds(disk, &table, crc, sectors, size);
            Ok(table)
        }
        Err(Error::Read) => Err(Error::Read),
        // With no backup either, say what was wrong with the primary.
        Err(primary) => read_table(disk, sectors - 1, sectors, size)
            .map(|(table, _)| table)
            .map_err(|backup| match backup {
                Error::NoTable => primary,
                other => other,
            }),
    }
}

/// A partition to write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spec<'a> {
    /// The entry it is written to, from 0: below 128, and no other's.
    pub index: u32,
    pub kind: Guid,
    pub guid: Guid,
    pub first: u64,
    pub last: u64,
    /// Its entry's attribute bits, written as given: 0 for a new partition.
    pub attributes: u64,
    pub name: &'a str,
}

/// The first LBA at or after `lba` on a 1 MiB boundary, on a disk of 512-byte
/// sectors.
pub fn align(lba: u64) -> u64 {
    align_in(SECTOR, lba)
}

/// The first LBA at or after `lba` on a 1 MiB boundary, on a disk of
/// `sector`-byte sectors.
pub fn align_in(sector: usize, lba: u64) -> u64 {
    lba.next_multiple_of((1 << 20) / sector as u64)
}

/// The last usable LBA of a disk of `sectors` 512-byte sectors this crate writes.
pub fn last_usable(sectors: u64) -> u64 {
    last_usable_in(SECTOR, sectors)
}

/// The last usable LBA of a disk of `sectors` sectors of `sector` bytes this
/// crate writes.
pub fn last_usable_in(sector: usize, sectors: u64) -> u64 {
    sectors - 2 - entry_sectors(sector)
}

/// Every partition type GUID this crate names. They are fixed for good: the
/// kernel and the firmware find partitions by them. The disk's own GUID and
/// each partition's are unique per image (ADR 0008 §1), and never one of these.
/// A new `*_TYPE` constant goes here too; `every_type_constant_is_in_types`
/// fails until it does.
pub const TYPES: [Guid; 6] = [
    ESP_TYPE,
    KAI_DATA_TYPE,
    KAI_CACHE_TYPE,
    KAI_R_TYPE,
    KAI_A_TYPE,
    KAI_B_TYPE,
];

/// The sectors a GPT of `parts` on a disk of `sectors` takes, as (LBA, bytes):
/// the protective MBR, the primary header and array, the backup array and header.
/// Nothing in between is touched. Each part is written to its own entry
/// ([`Spec::index`]), the others left zero. Refused when it does not fit, when
/// two parts share an entry or one's is past the 128th, or when a unique GUID
/// is not one: the disk's or a partition's GUID that is zero, a type GUID, or
/// the same as the disk's or another partition's. Two disks or partitions with
/// one GUID are what makes firmware and the kernel pick the wrong one.
pub fn layout(
    sectors: u64,
    disk_guid: Guid,
    parts: &[Spec<'_>],
) -> Result<Vec<(u64, Vec<u8>)>, Error> {
    layout_in(SECTOR, sectors, disk_guid, parts)
}

/// [`layout`] for a disk of `sectors` sectors of `sector` bytes (512 or
/// 4096): LBAs, the partitions' included, are the disk's, and each sector
/// written is `sector` bytes.
pub fn layout_in(
    sector: usize,
    sectors: u64,
    disk_guid: Guid,
    parts: &[Spec<'_>],
) -> Result<Vec<(u64, Vec<u8>)>, Error> {
    if !sector_ok(sector) {
        return Err(Error::SectorSize);
    }
    let entry_sectors = entry_sectors(sector);
    if sectors < 2 * (1 + entry_sectors) + 2 || parts.len() > ENTRIES as usize {
        return Err(Error::BadLayout);
    }
    let not_unique = |g: Guid| g == Guid::default() || TYPES.contains(&g);
    if not_unique(disk_guid) {
        return Err(Error::BadLayout);
    }
    let last = last_usable_in(sector, sectors);
    let mut array = vec![0u8; (ENTRIES * ENTRY_BYTES) as usize];
    for (i, part) in parts.iter().enumerate() {
        let overlaps = parts[..i]
            .iter()
            .any(|p| part.first <= p.last && p.first <= part.last);
        if part.index >= ENTRIES
            || parts[..i].iter().any(|p| p.index == part.index)
            || part.first > part.last
            || part.first < first_usable(sector)
            || part.last > last
            || overlaps
            || part.kind == Guid::default()
            || not_unique(part.guid)
            || part.guid == disk_guid
            || parts[..i].iter().any(|p| p.guid == part.guid)
            || part.name.encode_utf16().count() > NAME_UNITS
        {
            return Err(Error::BadLayout);
        }
        let at = part.index as usize * ENTRY_BYTES as usize;
        let entry = &mut array[at..at + ENTRY_BYTES as usize];
        entry[..16].copy_from_slice(&part.kind.0);
        entry[16..32].copy_from_slice(&part.guid.0);
        entry[32..40].copy_from_slice(&part.first.to_le_bytes());
        entry[40..48].copy_from_slice(&part.last.to_le_bytes());
        entry[48..56].copy_from_slice(&part.attributes.to_le_bytes());
        for (j, unit) in part.name.encode_utf16().enumerate() {
            entry[56 + 2 * j..58 + 2 * j].copy_from_slice(&unit.to_le_bytes());
        }
    }
    let crc = crc32(&array);
    let backup_array = sectors - 1 - entry_sectors;
    let whole = |mut bytes: Vec<u8>| {
        bytes.resize(bytes.len().next_multiple_of(sector), 0);
        bytes
    };
    Ok(vec![
        (0, whole(protective_mbr(sectors).to_vec())),
        (
            1,
            whole(header_sector(sector, sectors, true, crc, disk_guid).to_vec()),
        ),
        (2, array.clone()),
        (backup_array, array),
        (
            sectors - 1,
            whole(header_sector(sector, sectors, false, crc, disk_guid).to_vec()),
        ),
    ])
}

fn protective_mbr(sectors: u64) -> [u8; SECTOR] {
    let mut s = [0u8; SECTOR];
    let entry = &mut s[446..462];
    entry[1..4].copy_from_slice(&[0x00, 0x02, 0x00]);
    entry[4] = 0xEE;
    entry[5..8].copy_from_slice(&[0xFF, 0xFF, 0xFF]);
    entry[8..12].copy_from_slice(&1u32.to_le_bytes());
    let size = u32::try_from(sectors - 1).unwrap_or(u32::MAX);
    entry[12..16].copy_from_slice(&size.to_le_bytes());
    s[510] = 0x55;
    s[511] = 0xAA;
    s
}

fn header_sector(
    sector: usize,
    sectors: u64,
    primary: bool,
    entries_crc: u32,
    disk: Guid,
) -> [u8; SECTOR] {
    let last = sectors - 1;
    let (mine, other, entries_at) = match primary {
        true => (1, last, 2),
        false => (last, 1, last - entry_sectors(sector)),
    };
    let mut s = [0u8; SECTOR];
    s[..8].copy_from_slice(b"EFI PART");
    s[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    s[12..16].copy_from_slice(&HEADER_BYTES.to_le_bytes());
    s[24..32].copy_from_slice(&mine.to_le_bytes());
    s[32..40].copy_from_slice(&other.to_le_bytes());
    s[40..48].copy_from_slice(&first_usable(sector).to_le_bytes());
    s[48..56].copy_from_slice(&last_usable_in(sector, sectors).to_le_bytes());
    s[56..72].copy_from_slice(&disk.0);
    s[72..80].copy_from_slice(&entries_at.to_le_bytes());
    s[80..84].copy_from_slice(&ENTRIES.to_le_bytes());
    s[84..88].copy_from_slice(&ENTRY_BYTES.to_le_bytes());
    s[88..92].copy_from_slice(&entries_crc.to_le_bytes());
    let crc = crc32(&s[..HEADER_BYTES as usize]);
    s[16..20].copy_from_slice(&crc.to_le_bytes());
    s
}
