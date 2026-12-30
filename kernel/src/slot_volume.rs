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

/// The `release_seq` that kai-a's and kai-b's `boot/slot` name.
pub fn releases() -> (Option<u32>, Option<u32>) {
    (release(Slot::A), release(Slot::B))
}

/// The boot disk's GPT GUID, from the file Limine loaded the kernel from;
/// `None` when it names none.
pub fn boot_disk() -> Option<diskmap::Guid> {
    // limine 0.6.5's `File` leaves out the unused word Limine has after
    // `media_type`, so the GUID starts 4 bytes into its `gpt_disk_uuid`. A
    // version that puts it right stops the build here.
    const { assert!(core::mem::offset_of!(limine::file::File, gpt_disk_uuid) == 60) };
    let file = crate::EXECUTABLE_FILE.response()?.executable_file();
    let (start, end) = (file.gpt_disk_uuid, file.gpt_part_uuid.a);
    let hex = |u: limine::uuid::Uuid| (u.a, u.b, u.c, u.d);
    crate::log!(
        "loader file: rev {} media {} ip {:x} port {:x} part {:x} mbr {:x} disk {:x?} gpt-part {:x?} fs {:x?} path {:?}",
        file.revision,
        file.media_type,
        file.tftp_ip,
        file.tftp_port,
        file.partition_index,
        file.mbr_disk_id,
        hex(file.gpt_disk_uuid),
        hex(file.gpt_part_uuid),
        hex(file.part_uuid),
        file.path()
    );
    // The bytes as the GPT has them.
    let mut guid = [0u8; 16];
    guid[..2].copy_from_slice(&start.b.to_le_bytes());
    guid[2..4].copy_from_slice(&start.c.to_le_bytes());
    guid[4..12].copy_from_slice(&start.d);
    guid[12..].copy_from_slice(&end.to_le_bytes());
    (guid != [0; 16]).then_some(diskmap::Guid(guid))
}

/// The `release_seq` the `kai-slot 1` record at `boot/slot` in system slot
/// `slot`'s volume on the boot disk names; `None` when the boot disk has no
/// such partition, its volume does not mount, or the record is missing or
/// does not parse.
fn release(slot: Slot) -> Option<u32> {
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
