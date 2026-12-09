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
//! What a write-back through [`layout_in`] does not keep, since [`Table`]
//! does not carry it: each entry's attribute bits (written as zero); a name's
//! lone surrogate (read, and written, as U+FFFD); the entries' places (they
//! are written packed in the table's order, so a new partition takes the
//! entry after the last and a deleted one's followers move up one; Kai finds
//! partitions by type and unique GUID); and a header laid out otherwise
//! (written as diskmap's, 128 entries of 128 bytes at LBA 2 and just before
//! the backup header). LBA 0 is not written: the protective MBR does not
//! change with the partitions, and a disk another system boots may keep boot
//! code there.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{
    ENTRIES, Error, Guid, NAME_UNITS, Partition, Spec, TYPES, Table, align_in, entry_sectors,
    first_usable, last_usable_in, layout_in, sector_ok,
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
    /// The largest free extent, the first of equals.
    Largest,
    /// Inside this extent, which must lie in the usable LBAs and over no
    /// partition. The partition starts at its first 1 MiB boundary.
    In(Extent),
}

/// A partition to add.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Add<'a> {
    /// Its type, which is not zero: a zero type marks an unused entry.
    pub kind: Guid,
    /// Its unique GUID, from the caller's source (the editor has none of its
    /// own): not zero, and no GUID already on the disk or one of [`TYPES`].
    pub guid: Guid,
    /// As GPT stores it: at most 36 UTF-16 units, with no NUL (the reader
    /// stops at one) and no lone surrogate.
    pub name: &'a [u16],
    pub place: Place,
    /// Its length in sectors, or `None` for all of the place.
    pub sectors: Option<u64>,
}

/// Why an edit, or a table to edit, is refused. A refused edit changes nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditError {
    /// The disk's sectors are neither 512 bytes nor 4 KiB.
    SectorSize,
    /// The table is not one of a disk of this many sectors: the disk cannot
    /// hold two copies or overflows a byte count, or the table's usable range
    /// is backwards, starts over the primary header, reaches the backup
    /// header or leaves nothing the writer can use.
    Geometry,
    /// diskmap's writer refuses the table as it is (more than 128 partitions,
    /// overlaps, GUIDs that are not unique, a partition where it puts an
    /// array, ...), so it cannot be written back.
    Unwritable(Error),
    /// The table already has 128 partitions.
    Full,
    /// A type GUID of zero.
    ZeroType,
    /// A unique GUID that is zero, one of [`TYPES`], the new partition's type,
    /// or the disk's or a partition's GUID or type.
    NotUnique,
    /// A name of more than 36 UTF-16 units.
    NameTooLong,
    /// A name with a NUL or a lone surrogate.
    BadName,
    /// Sectors outside the usable LBAs, or an extent that ends before it
    /// starts.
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
}

/// A table being edited, on a disk of `sectors` sectors of `sector` bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Editor {
    table: Table,
    sector: usize,
    sectors: u64,
}

impl Editor {
    /// Takes `table`, read from a disk of `sectors` sectors of `sector` bytes
    /// (the disk's own [`Disk::sectors`](crate::Disk::sectors) and
    /// [`Disk::sector_size`](crate::Disk::sector_size): the backup is written
    /// at its last sector). Refused unless the table can be written back as
    /// it is. Its usable range becomes the narrower of the table's and the
    /// writer's, so the end of a disk grown since its table was written is
    /// offered only once the table has been written and read again.
    /// [`Table::from_backup`] is kept: it says the primary copy was bad, and
    /// a write replaces it.
    pub fn new(mut table: Table, sector: usize, sectors: u64) -> Result<Editor, EditError> {
        if !sector_ok(sector) {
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
        table.first_usable = first;
        table.last_usable = last;
        Ok(Editor {
            table,
            sector,
            sectors,
        })
    }

    /// The table as edited so far.
    pub fn table(&self) -> &Table {
        &self.table
    }

    /// The free extents in LBA order: each run of usable sectors no partition
    /// holds, from its first 1 MiB boundary ([`align_in`]) to its end. A run
    /// with no boundary in it is not listed.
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

    /// Adds a partition and returns it. It starts on a 1 MiB boundary and
    /// lies wholly inside the place asked; the table must have fewer than 128
    /// partitions.
    pub fn add(&mut self, add: Add<'_>) -> Result<&Partition, EditError> {
        if self.table.partitions.len() >= ENTRIES as usize {
            return Err(EditError::Full);
        }
        if add.kind == Guid::default() {
            return Err(EditError::ZeroType);
        }
        let g = add.guid;
        if g == Guid::default()
            || TYPES.contains(&g)
            || g == add.kind
            || g == self.table.disk_guid
            || self
                .table
                .partitions
                .iter()
                .any(|p| p.guid == g || p.kind == g)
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
        let at = self.table.partitions.len();
        self.table.partitions.push(Partition {
            kind: add.kind,
            guid: g,
            first,
            last,
            name,
        });
        Ok(&self.table.partitions[at])
    }

    /// Deletes the partition with unique GUID `guid` and returns it.
    pub fn delete(&mut self, guid: Guid) -> Result<Partition, EditError> {
        let at = self.index(guid)?;
        Ok(self.table.partitions.remove(at))
    }

    /// Grows the partition with unique GUID `guid` into the free space right
    /// after it, to `sectors` in all or, given `None`, to the next partition
    /// or the last usable LBA. Its first LBA stays.
    pub fn grow(&mut self, guid: Guid, sectors: Option<u64>) -> Result<&Partition, EditError> {
        let at = self.index(guid)?;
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
        self.table.partitions[at].last = new_last;
        Ok(&self.table.partitions[at])
    }

    /// The sectors to write, as `(LBA, bytes)` in whole sectors from diskmap's
    /// writer: the primary header and array, then the backup's array and
    /// header. Written in that order, with a flush between the two copies, a
    /// write cut short leaves one whole copy for [`read`](crate::read) to
    /// find. LBA 0 is left out.
    pub fn write(&self) -> Result<Vec<(u64, Vec<u8>)>, EditError> {
        let specs = specs(&self.table.partitions);
        let mut out = layout_in(self.sector, self.sectors, self.table.disk_guid, &specs)
            .map_err(EditError::Unwritable)?;
        out.retain(|(lba, _)| *lba != 0);
        Ok(out)
    }

    fn largest(&self) -> Option<Extent> {
        self.free().into_iter().fold(None, |best, e| match best {
            Some(b) if b.sectors() >= e.sectors() => Some(b),
            _ => Some(e),
        })
    }

    fn index(&self, guid: Guid) -> Result<usize, EditError> {
        self.table
            .partitions
            .iter()
            .position(|p| p.guid == guid)
            .ok_or(EditError::NoPartition)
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

fn specs(parts: &[Partition]) -> Vec<Spec<'_>> {
    parts
        .iter()
        .map(|p| Spec {
            kind: p.kind,
            guid: p.guid,
            first: p.first,
            last: p.last,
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
