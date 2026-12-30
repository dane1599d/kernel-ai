//! Updates (ADR 0008 §10): what an `Update` handle reaches. Only the `updated`
//! service holds one. It covers the slots R, A and B and the boot record
//! (`KaiBootState`), never the ESP or `kai-data`.

/// Slot numbers, as the SLOT_* calls take them and `bootslot::Slot` numbers them.
pub const R: u64 = 0;
pub const A: u64 = 1;
pub const B: u64 = 2;
/// The update disk (ADR 0008 §12, virtio serial `kai-update`), read-only: what
/// SLOT_INFO and SLOT_READ take in place of a slot. Never written.
pub const DISK: u64 = 3;
/// The import disk (P4 task 10, virtio serial `kai-import`): a GGUF file the
/// model manager imports into the store, read-only as [`DISK`] is. Never
/// written, and never the boot model ([`crate::model::may_be_model`]).
pub const IMPORT: u64 = 4;
/// The serials those two disks are found by.
pub const DISK_SERIAL: &str = "kai-update";
pub const IMPORT_SERIAL: &str = "kai-import";
/// Whether the disk with `serial`, whose first sector is `first`, may be the
/// update disk when none has [`DISK_SERIAL`]: it starts as `kai-bundle 1` does
/// and has no other role, as [`crate::model::may_be_model`].
pub fn may_be_update(serial: &str, first: &[u8]) -> bool {
    use crate::model::{ROLE_SERIALS, SERIAL};
    first.starts_with(b"KAIBNDL1") && serial != SERIAL && !ROLE_SERIALS.contains(&serial)
}

/// "No slot": the one-shot BOOTREC_SET deletes, or the active slot off a slot disk.
pub const NONE: u64 = 0xFF;

/// The object an `Update` handle names: the slots and the boot record of the
/// boot disk.
pub const SYSTEM: u64 = 1;

/// Bytes in a sector: every offset and length the SLOT_* calls take is in them.
pub const SECTOR: u64 = 512;
/// The largest block a boot disk may have (G58): a disk of 4 KiB blocks takes
/// only whole ones, so `updated` starts every SLOT_WRITE on a `BLOCK` and
/// makes it whole blocks. An image's last piece is padded with zeros
/// (`updatenet::blocks`); a slot copy rounds its length up to whole blocks.
pub const BLOCK: u64 = 4096;
/// The most one SLOT_READ or SLOT_WRITE moves.
pub const MAX_IO: u64 = 128 * 1024;
// A full piece of MAX_IO is whole blocks.
const _: () = assert!(MAX_IO.is_multiple_of(BLOCK));
/// `KaiBootState`'s size (`bootslot::BYTES`).
pub const RECORD_BYTES: u64 = 64;

/// Filled in by [`crate::call::SLOT_INFO`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct SlotInfo {
    /// The slot partition's length in sectors; sector 0 is its first.
    pub sectors: u64,
    /// The most sectors one call moves: [`MAX_IO`] / [`SECTOR`].
    pub max_sectors: u64,
    /// The slot this boot runs in, or [`NONE`].
    pub active: u64,
    /// [`WRITABLE`] when SLOT_WRITE would take this slot now.
    pub flags: u64,
}

/// SLOT_WRITE takes this slot now: not the active one, and not R unless the
/// active slot is committed.
pub const WRITABLE: u64 = 1 << 0;
