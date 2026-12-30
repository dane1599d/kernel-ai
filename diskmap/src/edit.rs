//! A GPT edited in memory (P6 plan H-1, the host half of partitioning): a
//! table [`read`](crate::read) from a disk lists its free extents, takes a
//! partition added, deleted or grown into the free space right after it, and
//! is written back through [`layout_in`], the writer every new disk is made
//! with, so both headers get fresh CRCs and the backup array and header stay
//! in step with the primary's.
//!
//! Nothing here touches a disk: [`Editor::write`] returns the sectors to
//! write. An edit is checked as [`layout_in`] checks a layout before anything
//! changes, so a refused edit leaves the table exactly as it was, and a table
//! the editor holds can always be written.
//!
//! Only a table laid out as diskmap writes one is taken: 128 entries of 128
//! bytes, the primary's array at LBA 2 and the first usable LBA right after
//! it, the backup's array just before its header at the disk's last LBA
//! (Windows, Linux's tools and macOS lay a table out the same way). So a
//! write-back covers only sectors the table's own copies held, and LBA 0 when
//! every byte of it is zero. Three tables are taken only when the caller asks
//! ([`Allow`]), since writing them back covers sectors that may be another
//! system's now: one on a disk grown since it was written, one read from the
//! backup, whose write puts the primary copy back, and one whose backup is
//! bad, whose write puts the backup back. A write-back keeps
//! each partition's entry (its number: a new partition takes the lowest free
//! one, and a deleted one leaves a hole), its attribute bits, and a
//! protective or hybrid MBR as it is. A hybrid MBR's other entries stay
//! true: an edit over the sectors one of them covers is refused. A write-back
//! does not keep a name's lone surrogate (read, and written, as U+FFFD).

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::{
    ENTRIES, ENTRY_BYTES, Error, Guid, NAME_UNITS, Partition, SECTOR, Spec, TYPES, Table, align_in,
    entry_sectors, first_usable, last_usable_in, layout_in, sector_ok, u32_at,
};

/// A run of free sectors, first and last LBA inclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Extent {
    pub first: u64,
    pub last: u64,
}

impl Extent {
    /// Its length in sectors: 0 when it ends before it starts.
    pub fn sectors(&self) -> u64 {
        self.last
            .checked_sub(self.first)
            .map_or(0, |n| n.saturating_add(1))
    }
}

/// Where a partition is added.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// The largest free extent ([`Editor::free`]), the first of equals. It is
    /// picked before a hybrid MBR's other entries are looked at: when the
    /// partition placed in it touches the sectors one covers
    /// ([`Editor::hybrid`]), the add is refused ([`EditError::Hybrid`]) even
    /// if another extent has room, and one that stops short of them is taken
    /// though the extent reaches them. For an extent clear of them, give
    /// [`Place::In`] one from [`Editor::free`] less [`Editor::hybrid`].
    Largest,
    /// Inside this extent, which must lie in the usable LBAs and over no
    /// partition. The partition starts at its first 1 MiB boundary.
    In(Extent),
}

/// A partition to add. It gets the lowest free entry and no attribute bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Add<'a> {
    /// Its type, which is not zero (a zero type marks an unused entry), and
    /// not the disk's or a partition's unique GUID.
    pub kind: Guid,
    /// Its unique GUID, from the caller's source (the editor has none of its
    /// own): not zero, and no GUID already on the disk or one of [`TYPES`].
    pub guid: Guid,
    /// As GPT stores it, without GPT's NUL padding: at most 36 UTF-16 units,
    /// none of them NUL (the reader stops at one), and no lone surrogate.
    pub name: &'a [u16],
    pub place: Place,
    /// Its length in sectors, or `None` for all of the place.
    pub sectors: Option<u64>,
}

/// What [`Editor::allowing`] takes beyond a table written back as it is:
/// each writes sectors the table's copies did not hold when it was read,
/// which may be another system's now, so the caller asks the user first, as
/// parted does. [`Editor::new`] allows neither.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Allow {
    /// A disk grown since its table was written ([`EditError::Grown`]), as
    /// parted takes one when told to fix the GPT to use all the space. The
    /// partitions keep to the table's usable range until it has been written
    /// and read again, and [`Editor::write`] moves the backup copy to the
    /// disk's end, over sectors past the old end that the table never held:
    /// another system may keep data at a disk's end (a fake-RAID member's
    /// metadata). LBA 0 is left as it is, so a protective MBR's size field
    /// still gives the old size; diskmap and kaimbr take an MBR as GPT's by
    /// its 0xEE entry at LBA 1, whatever its size.
    pub grown: bool,
    /// A table read from the backup ([`EditError::FromBackup`]): its primary
    /// copy is bad, and [`Editor::write`] puts it back over LBA 1 to the end
    /// of its array, whatever holds those sectors now. `mkswap` run over a
    /// GPT disk of 512-byte sectors keeps LBA 0 and 1 and puts its own header
    /// over the primary's array, so that write takes away a swap area's
    /// signature and any hibernation image in it. LBA 0 must still say the
    /// disk is GPT's ([`EditError::BackupOnly`]); on 4Kn, `mkswap`'s header
    /// starts in LBA 0, past the MBR's 512 bytes ([`EditError::ForeignMbr`]).
    ///
    /// Also a table read from the primary whose backup is bad
    /// ([`EditError::BadBackup`]): [`Editor::write`] puts the backup back
    /// over its array and header at the disk's end, whatever holds those
    /// sectors now; on a grown disk ([`Allow::grown`] too), whose backup is
    /// checked at the old end, it zeroes the old backup header there. `mdadm
    /// --metadata=1.0` over a whole GPT disk puts its superblock in the
    /// backup's array and leaves LBA 0 and the primary as they were until
    /// the array is written to, so that write takes the superblock away.
    pub repair: bool,
}

/// Why an edit, or a table to edit, is refused. A refused edit changes nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditError {
    /// The disk's sectors are neither 512 bytes nor 4 KiB, or the LBA 0
    /// given is not one whole sector.
    SectorSize,
    /// The table is not one of a disk of this many sectors: the disk cannot
    /// hold two copies or overflows a byte count, or the table's usable range
    /// is backwards, starts over the primary header, reaches the backup
    /// header, leaves nothing the writer can use or is laid out for a larger
    /// disk.
    Geometry,
    /// The table is not laid out as diskmap writes one: not 128 entries of
    /// 128 bytes, an array elsewhere than LBA 2 (or just before the backup
    /// header), a first usable LBA other than the one right after the
    /// primary's array, or an AlternateLBA that is not where its usable range
    /// puts the other header. Writing diskmap's layout over it would put an
    /// array on sectors its own never covered: a bootloader kept after a
    /// smaller array, or in the gap before an array moved further in.
    Layout,
    /// The disk has grown since the table was written: its backup header is
    /// where the disk used to end, and its last usable LBA is below the
    /// writer's. [`Editor::new`] refuses it; [`Editor::allowing`] takes it
    /// with [`Allow::grown`].
    Grown,
    /// The table was read from the backup ([`Table::from_backup`]): its
    /// primary copy is bad, and a write would put it back over whatever
    /// holds its sectors now. [`Editor::new`] refuses it;
    /// [`Editor::allowing`] takes it with [`Allow::repair`].
    FromBackup,
    /// The table was read from the primary, but its backup copy is bad
    /// ([`Table::backup_ok`]: it does not read, is another table, or has its
    /// array outside the spec's window after the usable range): its
    /// sectors may be another system's now (an md metadata 1.0 superblock),
    /// and a write would put the backup back over them, as one read from
    /// the backup puts the primary back ([`EditError::FromBackup`]).
    /// [`Editor::new`] refuses it; [`Editor::allowing`] takes it with
    /// [`Allow::repair`], as parted asks before it fixes a corrupt backup.
    BadBackup,
    /// LBA 0 is not GPT's: an MBR (0x55AA) with no 0xEE entry, or one that
    /// does not start at LBA 1 or is empty (an MBR disk with an old GPT left
    /// on it is the MBR's), or on 4Kn one with anything but zeros past its
    /// 512 bytes, which UEFI reserves as zero (`mkswap`'s header); or, with
    /// no 0x55AA, anything but zeros in the whole sector (a Sun label, a file
    /// system's superblock, boot code, a 4Kn sector's bytes past the MBR's
    /// 512). A write would take it away.
    ForeignMbr,
    /// The table was read from the backup and LBA 0 has no MBR signature, so
    /// nothing on the disk but the backup says it is GPT's: the sectors the
    /// primary copy takes may be another format's now (a whole disk LVM
    /// physical volume's label, a LUKS header), with an old GPT's backup left
    /// at the end. Refused even with [`Allow::repair`].
    BackupOnly,
    /// diskmap's writer refuses the table as it is (more than 128 partitions,
    /// two in one entry, overlaps, GUIDs that are not unique, a partition
    /// where it puts an array, ...), so it cannot be written back.
    Unwritable(Error),
    /// The table already has 128 partitions.
    Full,
    /// A type GUID of zero.
    ZeroType,
    /// A unique GUID that is zero, one of [`TYPES`], the new partition's type,
    /// or the disk's or a partition's GUID or type; or a type that is the
    /// disk's or a partition's unique GUID.
    NotUnique,
    /// A name of more than 36 UTF-16 units.
    NameTooLong,
    /// A name with a NUL or a lone surrogate.
    BadName,
    /// Sectors outside the usable LBAs, or an extent that ends before it
    /// starts. An extent both over a partition and outside the usable LBAs
    /// is this when it starts before the first usable LBA (or ends before it
    /// starts), and [`EditError::Overlap`] when it ends past the last one.
    OutsideUsable,
    /// Sectors over a partition.
    Overlap,
    /// No free extent, or too little room where asked for the length asked (a
    /// length of 0 included), or nothing free right after a partition to grow.
    NoSpace,
    /// A grow to fewer sectors than the partition has, which would cut off
    /// its end.
    Shrink,
    /// No partition has that unique GUID.
    NoPartition,
    /// The edit touches sectors one of a hybrid MBR's other entries covers
    /// (gdisk makes one for a disk a BIOS boots too, with a FAT partition
    /// in it): an add or a grow into them, or a delete or grow of a
    /// partition over them. The MBR is kept as it is, so its entry would go
    /// on naming sectors the GPT then gives to another partition, or a
    /// partition that has changed. Checked after every other refusal.
    Hybrid,
}

/// A table being edited, on a disk of `sectors` sectors of `sector` bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Editor {
    table: Table,
    sector: usize,
    sectors: u64,
    /// LBA 0 is all zeros, so a protective MBR is written there.
    mbr: bool,
    /// The disk has grown: the backup copy moves to its end, written first.
    grown: bool,
    /// The old backup header, zeroed last once the copy has moved, unless the
    /// new backup array covers it.
    stale: Option<u64>,
    /// The sectors a hybrid MBR's other entries cover, which no edit touches.
    hybrid: [Option<Extent>; 4],
}

impl Editor {
    /// Takes `table`, read from a disk of `sectors` sectors of `sector` bytes
    /// (the disk's own [`Disk::sectors`](crate::Disk::sectors) and
    /// [`Disk::sector_size`](crate::Disk::sector_size): the backup is written
    /// at its last sector) whose LBA 0 is `lba0`, all `sector` bytes of it.
    /// Refused unless the table can be written back as it is and is laid out
    /// as diskmap writes one on this disk ([`EditError::Layout`]); unless LBA
    /// 0 is a protective or hybrid MBR (left as it is) or, for a table read
    /// from the primary, all zeros (a protective MBR is written there); and
    /// when the disk has grown ([`EditError::Grown`]), the table was read
    /// from the backup ([`EditError::FromBackup`]) or its backup is bad
    /// ([`EditError::BadBackup`]), which [`Editor::allowing`] takes when
    /// asked.
    pub fn new(
        table: Table,
        lba0: &[u8],
        sector: usize,
        sectors: u64,
    ) -> Result<Editor, EditError> {
        Editor::allowing(table, lba0, sector, sectors, Allow::default())
    }

    /// As [`Editor::new`], and takes too what `allow` allows; it refuses
    /// everything else [`Editor::new`] does. A table read from the backup
    /// keeps [`Table::from_backup`] through every edit, and its write puts
    /// the primary copy back; one whose backup is bad keeps
    /// [`Table::backup_ok`], and its write puts the backup back first.
    pub fn allowing(
        mut table: Table,
        lba0: &[u8],
        sector: usize,
        sectors: u64,
        allow: Allow,
    ) -> Result<Editor, EditError> {
        if !sector_ok(sector) || lba0.len() != sector {
            return Err(EditError::SectorSize);
        }
        if sectors < 2 * (1 + entry_sectors(sector)) + 2
            || sectors.checked_mul(sector as u64).is_none()
        {
            return Err(EditError::Geometry);
        }
        if table.first_usable < 2
            || table.first_usable > table.last_usable
            || table.last_usable >= sectors - 1
        {
            return Err(EditError::Geometry);
        }
        let first = table.first_usable.max(first_usable(sector));
        let last = table.last_usable.min(last_usable_in(sector, sectors));
        if first > last {
            return Err(EditError::Geometry);
        }
        let (write_mbr, hybrid) = match holds(lba0) {
            Lba0::Gpt => (false, others(lba0)),
            Lba0::Foreign => return Err(EditError::ForeignMbr),
            // No 0x55AA: nothing but the backup says the disk is GPT's.
            Lba0::Zero | Lba0::Unsigned if table.from_backup => {
                return Err(EditError::BackupOnly);
            }
            Lba0::Unsigned => return Err(EditError::ForeignMbr),
            Lba0::Zero => (true, [None; 4]),
        };
        layout_in(sector, sectors, table.disk_guid, &specs(&table.partitions))
            .map_err(EditError::Unwritable)?;
        for p in &table.partitions {
            if p.first < first || p.last > last {
                return Err(EditError::OutsideUsable);
            }
            if p.name.contains('\0') {
                return Err(EditError::BadName);
            }
        }
        let grown = laid_out(&table, sector, sectors)?;
        if grown && !allow.grown {
            return Err(EditError::Grown);
        }
        if table.from_backup && !allow.repair {
            return Err(EditError::FromBackup);
        }
        if !table.backup_ok && !allow.repair {
            return Err(EditError::BadBackup);
        }
        // The writer took the entries, so they are unique and below 128; in
        // entry order, the lowest free one is the first out of place.
        table.partitions.sort_unstable_by_key(|p| p.index);
        let backup_array = sectors - 1 - entry_sectors(sector);
        let stale = (grown && table.alternate < backup_array).then_some(table.alternate);
        Ok(Editor {
            table,
            sector,
            sectors,
            mbr: write_mbr,
            grown,
            stale,
            hybrid,
        })
    }

    /// The table as edited so far, its partitions in entry order.
    pub fn table(&self) -> &Table {
        &self.table
    }

    /// The sectors a hybrid MBR's other entries cover, in the MBR's entry
    /// order, as its entries give them (they may reach past the usable
    /// LBAs). No edit touches them ([`EditError::Hybrid`]); none, for a
    /// protective MBR or a table given a new one.
    pub fn hybrid(&self) -> impl Iterator<Item = Extent> + '_ {
        self.hybrid.iter().flatten().copied()
    }

    /// The free extents in LBA order: each run of usable sectors no partition
    /// holds, from its first 1 MiB boundary ([`align_in`]) to its end. A run
    /// with no boundary in it is not listed. The sectors a hybrid MBR's
    /// other entries cover are not taken out: an extent may lie partly or
    /// wholly over them ([`Editor::hybrid`]), and an add there is refused
    /// ([`EditError::Hybrid`]).
    pub fn free(&self) -> Vec<Extent> {
        let mut used: Vec<(u64, u64)> = self
            .table
            .partitions
            .iter()
            .map(|p| (p.first, p.last))
            .collect();
        used.sort_unstable();
        let mut out = Vec::with_capacity(used.len() + 1);
        let end = self.table.last_usable + 1;
        let mut at = self.table.first_usable;
        for (first, last) in used.into_iter().chain([(end, end)]) {
            if first > at {
                let start = align_in(self.sector, at);
                if start < first {
                    out.push(Extent {
                        first: start,
                        last: first - 1,
                    });
                }
            }
            at = last + 1;
        }
        out
    }

    /// Adds a partition and returns it. It starts on a 1 MiB boundary, lies
    /// wholly inside the place asked, and takes the lowest free entry; the
    /// table must have fewer than 128 partitions, and the partition no
    /// sector a hybrid MBR's other entries cover.
    pub fn add(&mut self, add: Add<'_>) -> Result<&Partition, EditError> {
        if self.table.partitions.len() >= ENTRIES as usize {
            return Err(EditError::Full);
        }
        if add.kind == Guid::default() {
            return Err(EditError::ZeroType);
        }
        let (g, kind) = (add.guid, add.kind);
        let disk = self.table.disk_guid;
        if g == Guid::default()
            || TYPES.contains(&g)
            || g == kind
            || g == disk
            || kind == disk
            || self
                .table
                .partitions
                .iter()
                .any(|p| p.guid == g || p.kind == g || p.guid == kind)
        {
            return Err(EditError::NotUnique);
        }
        let name = name(add.name)?;
        let room = match add.place {
            Place::Largest => self.largest().ok_or(EditError::NoSpace)?,
            Place::In(extent) => {
                self.unused(extent.first, extent.last)?;
                extent
            }
        };
        let first = align_in(self.sector, room.first);
        let last = match add.sectors {
            None => room.last,
            Some(n) => n
                .checked_sub(1)
                .and_then(|n| first.checked_add(n))
                .ok_or(EditError::NoSpace)?,
        };
        if first > room.last || last > room.last {
            return Err(EditError::NoSpace);
        }
        self.clear_of_hybrid(first, last)?;
        let at = (0u32..)
            .zip(&self.table.partitions)
            .position(|(i, p)| p.index != i)
            .unwrap_or(self.table.partitions.len());
        self.table.partitions.insert(
            at,
            Partition {
                // Below 128: there are fewer partitions than that.
                index: at as u32,
                kind,
                guid: g,
                first,
                last,
                attributes: 0,
                name,
            },
        );
        Ok(&self.table.partitions[at])
    }

    /// Deletes the partition with unique GUID `guid` and returns it. Its
    /// entry is left empty; no other moves. Refused for a partition over any
    /// sector a hybrid MBR's other entries cover.
    pub fn delete(&mut self, guid: Guid) -> Result<Partition, EditError> {
        let at = self.position(guid)?;
        let p = &self.table.partitions[at];
        self.clear_of_hybrid(p.first, p.last)?;
        Ok(self.table.partitions.remove(at))
    }

    /// Grows the partition with unique GUID `guid` into the free space right
    /// after it, to `sectors` in all or, given `None`, to the next partition
    /// or the last usable LBA. Its first LBA, entry and attributes stay.
    /// Refused for a partition over any sector a hybrid MBR's other entries
    /// cover, or a grow into one.
    pub fn grow(&mut self, guid: Guid, sectors: Option<u64>) -> Result<&Partition, EditError> {
        let at = self.position(guid)?;
        let p = &self.table.partitions[at];
        let (first, last, now) = (p.first, p.last, p.sectors());
        let new_last = match sectors {
            Some(n) if n < now => return Err(EditError::Shrink),
            // `n - 1` cannot wrap: `n` is at least `now`, which is at least 1.
            Some(n) => first.checked_add(n - 1).ok_or(EditError::OutsideUsable)?,
            None => {
                let next = self.table.partitions.iter().map(|q| q.first);
                let room = next
                    .filter(|&q| q > last)
                    .min()
                    .map_or(self.table.last_usable, |q| q - 1);
                if room == last {
                    return Err(EditError::NoSpace);
                }
                room
            }
        };
        if new_last > last {
            self.unused(last + 1, new_last)?;
        }
        self.clear_of_hybrid(first, new_last)?;
        self.table.partitions[at].last = new_last;
        Ok(&self.table.partitions[at])
    }

    /// The sectors to write, as `(LBA, bytes)` in whole sectors from diskmap's
    /// writer, to be written in this order:
    /// - a protective MBR at LBA 0, only when LBA 0 was all zeros. An MBR
    ///   there is left as it is, a hybrid's other entries and a protective
    ///   one's size field with it: on a grown disk ([`Allow::grown`]) that
    ///   field still gives the old size;
    /// - the primary header and array, then the backup's array and header.
    ///   With a flush between the two copies, a write cut short leaves one
    ///   whole copy for [`read`](crate::read) to find, old or new;
    /// - when the backup is bad ([`EditError::BadBackup`]), the other way
    ///   round, so the old primary stays whole until the new backup is;
    /// - on a grown disk ([`Allow::grown`]), the other way round, since the
    ///   old backup is not where the reader looks for one: the new backup's
    ///   array and header at the disk's end, a flush, then the primary header
    ///   and array, a flush, then zeros over the old backup header (unless
    ///   the new backup array covered it), so the disk seen at its old size
    ///   again (an HPA put back, an image copied back) does not read the
    ///   table as it was before the edit.
    ///
    /// A write cut short between the copies (one changed, or changing, and
    /// the other not yet) leaves them unlike, so the next [`Editor::new`]
    /// refuses the table read back, old or new, as [`EditError::FromBackup`]
    /// or [`EditError::BadBackup`]: the caller asks the user again, and
    /// [`Allow::repair`] writes both copies in step. On a grown disk, a write
    /// cut short before the primary header lands reads as the old table,
    /// refused as [`EditError::Grown`] again; and as [`EditError::BadBackup`]
    /// too when the disk grew by no more than one array, since the first
    /// sector of the new backup array lands on the old copy, so a caller that
    /// allows only [`Allow::grown`] meets a second refusal (nothing is
    /// written unasked).
    pub fn write(&self) -> Result<Vec<(u64, Vec<u8>)>, EditError> {
        let specs = specs(&self.table.partitions);
        let out = layout_in(self.sector, self.sectors, self.table.disk_guid, &specs)
            .map_err(EditError::Unwritable)?;
        let Ok([mbr, primary, array, backup_array, backup]) = <[_; 5]>::try_from(out) else {
            return Err(EditError::Unwritable(Error::BadLayout));
        };
        let mut writes = Vec::with_capacity(6);
        if self.mbr {
            writes.push(mbr);
        }
        match self.grown || !self.table.backup_ok {
            false => writes.extend([primary, array, backup_array, backup]),
            true => writes.extend([backup_array, backup, primary, array]),
        }
        if let Some(lba) = self.stale {
            writes.push((lba, vec![0; self.sector]));
        }
        Ok(writes)
    }

    fn largest(&self) -> Option<Extent> {
        self.free().into_iter().fold(None, |best, e| match best {
            Some(b) if b.sectors() >= e.sectors() => Some(b),
            _ => Some(e),
        })
    }

    fn position(&self, guid: Guid) -> Result<usize, EditError> {
        self.table
            .partitions
            .iter()
            .position(|p| p.guid == guid)
            .ok_or(EditError::NoPartition)
    }

    /// Refused when a hybrid MBR's other entry covers any of `first..=last`.
    fn clear_of_hybrid(&self, first: u64, last: u64) -> Result<(), EditError> {
        let touches = |h: &Extent| first <= h.last && h.first <= last;
        match self.hybrid.iter().flatten().any(touches) {
            true => Err(EditError::Hybrid),
            false => Ok(()),
        }
    }

    /// Whether `first..=last` is usable and over no partition.
    fn unused(&self, first: u64, last: u64) -> Result<(), EditError> {
        if first > last || first < self.table.first_usable {
            return Err(EditError::OutsideUsable);
        }
        let parts = &self.table.partitions;
        if parts.iter().any(|p| first <= p.last && p.first <= last) {
            return Err(EditError::Overlap);
        }
        if last > self.table.last_usable {
            return Err(EditError::OutsideUsable);
        }
        Ok(())
    }
}

/// What LBA 0 holds: an MBR by kaimbr's rule, or none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lba0 {
    /// A protective or hybrid MBR: 0x55AA, and 0xEE entries, each starting
    /// at LBA 1 and not empty; on 4Kn, nothing but zeros past it.
    Gpt,
    /// No 0x55AA, and every byte of the sector zero: nothing there yet.
    Zero,
    /// No 0x55AA, but not all zeros: something else's.
    Unsigned,
    /// Another MBR: no 0xEE entry, or one elsewhere or empty; or on 4Kn,
    /// any MBR with bytes past its 512 that are not zero.
    Foreign,
}

/// What `s`, a whole LBA 0 of at least an MBR's 512 bytes, holds.
fn holds(s: &[u8]) -> Lba0 {
    if s[510..SECTOR] != [0x55, 0xAA] {
        return match s.iter().all(|&b| b == 0) {
            true => Lba0::Zero,
            false => Lba0::Unsigned,
        };
    }
    // UEFI reserves the rest of a protective MBR's sector as zero: anything
    // there is another format's (`mkswap`'s header on 4Kn).
    if s[SECTOR..].iter().any(|&b| b != 0) {
        return Lba0::Foreign;
    }
    let entries = s[446..510].as_chunks::<16>().0;
    let mut gpt = entries.iter().filter(|e| e[4] == 0xEE).peekable();
    let protective = |e: &[u8; 16]| u32_at(e, 8) == 1 && u32_at(e, 12) != 0;
    match gpt.peek().is_some() && gpt.all(protective) {
        true => Lba0::Gpt,
        false => Lba0::Foreign,
    }
}

/// The sectors an MBR's entries other than GPT's cover: each entry that is
/// neither empty (type 0, as kaimbr counts them) nor GPT's (0xEE), and not
/// 0 sectors long. Its LBAs are the disk's, as GPT's are.
fn others(s: &[u8]) -> [Option<Extent>; 4] {
    let mut out = [None; 4];
    for (o, e) in out.iter_mut().zip(s[446..510].as_chunks::<16>().0) {
        let (first, len) = (u64::from(u32_at(e, 8)), u64::from(u32_at(e, 12)));
        if e[4] != 0 && e[4] != 0xEE && len != 0 {
            // Both fit 32 bits, so this cannot overflow.
            *o = Some(Extent {
                first,
                last: first + len - 1,
            });
        }
    }
    out
}

/// Whether `t` is laid out as diskmap writes one on a disk of `sectors`
/// (false), or on a smaller one it has outgrown (true), as far as its header
/// says; refused otherwise.
fn laid_out(t: &Table, sector: usize, sectors: u64) -> Result<bool, EditError> {
    let es = entry_sectors(sector);
    let last = sectors - 1;
    // The backup header, as the header read gives it: the primary's
    // AlternateLBA, or the backup's own LBA.
    let (backup, array, other) = match t.from_backup {
        false => (t.alternate, 2, t.alternate),
        true => (last, last - es, 1),
    };
    if t.entries != ENTRIES
        || t.entry_bytes != ENTRY_BYTES
        || t.first_usable != first_usable(sector)
        || t.entries_at != array
        || t.alternate != other
        // `last_usable` is below `sectors - 1`, so this cannot overflow.
        || t.last_usable + 1 + es != backup
    {
        return Err(EditError::Layout);
    }
    match backup.cmp(&last) {
        core::cmp::Ordering::Equal => Ok(false),
        core::cmp::Ordering::Less => Ok(true),
        core::cmp::Ordering::Greater => Err(EditError::Geometry),
    }
}

fn specs(parts: &[Partition]) -> Vec<Spec<'_>> {
    parts
        .iter()
        .map(|p| Spec {
            index: p.index,
            kind: p.kind,
            guid: p.guid,
            first: p.first,
            last: p.last,
            attributes: p.attributes,
            name: &p.name,
        })
        .collect()
}

/// `units` as a name GPT can hold and the reader reads back the same.
fn name(units: &[u16]) -> Result<String, EditError> {
    if units.len() > NAME_UNITS {
        return Err(EditError::NameTooLong);
    }
    char::decode_utf16(units.iter().copied())
        .map(|c| match c {
            Ok('\0') | Err(_) => Err(EditError::BadName),
            Ok(c) => Ok(c),
        })
        .collect()
}
