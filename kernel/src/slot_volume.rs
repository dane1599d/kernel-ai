//! A system slot's `boot/slot` record, read from the slot's own FAT32 volume
//! through `espfat`, read-only: R rebuilds a lost `KaiBootState` from these
//! (ADR 0008 §4, [`bootslot::rebuild`]). Nothing here writes a slot; `updated`
//! alone does, through its SLOT_* calls.

use crate::block::{self, Device};
use bootslot::Slot;
use mm::dma::SECTOR;

/// The most of `boot/slot` read: the record is a few lines.
const RECORD_MAX: usize = 4096;

/// A partition as `espfat` reads it: one 512-byte sector at a time (the
/// block layer reads the whole block around one on a disk of 4 KiB blocks),
/// and never written.
struct Volume<'a>(&'a mut dyn Device);

impl espfat::Disk for Volume<'_> {
    fn read(&mut self, lba: u64, out: &mut [u8; espfat::SECTOR]) -> Result<(), espfat::IoError> {
        let data = self.0.read(lba, 1).map_err(|_| espfat::IoError)?;
        out.copy_from_slice(data.get(..espfat::SECTOR).ok_or(espfat::IoError)?);
        Ok(())
    }

    fn write(&mut self, _: u64, _: &[u8; espfat::SECTOR]) -> Result<(), espfat::IoError> {
        Err(espfat::IoError)
    }

    fn flush(&mut self) -> Result<(), espfat::IoError> {
        Ok(())
    }
}

/// The `release_seq` the `kai-slot 1` record at `boot/slot` in system slot
/// `slot`'s volume names; `None` when the scan found no such partition, its
/// volume does not mount, or the record is missing or does not parse.
pub fn release(slot: Slot) -> Option<u32> {
    const _: () = assert!(SECTOR as usize == espfat::SECTOR);
    let kind = match slot {
        Slot::A => diskmap::KAI_A_TYPE,
        Slot::B => diskmap::KAI_B_TYPE,
        Slot::R => return None,
    };
    block::with_partition(kind, |part| {
        let sectors = part.sectors();
        let mut volume = espfat::Volume::open(Volume(part), 0, sectors).ok()?;
        let record = volume.read_file("boot/slot", RECORD_MAX).ok()?;
        let text = core::str::from_utf8(&record).ok()?;
        Some(bootslot::slotfile::parse(text)?.release_seq)
    })
    .flatten()
}
