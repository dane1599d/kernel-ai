//! The `espfat_read` fuzz target's body (P8 row 1): what the kernel's recovery
//! slot does with a FAT32 volume it reads from a disk it does not trust (ADR
//! 0008 section 12, #1737). `fuzz/fuzz_targets/espfat_read.rs` includes this
//! file, and `espfat/tests/common/mod.rs` it builds on, by `#[path]`, and
//! `espfat/tests/hostile.rs` runs it over the seeds and their mutations.
//!
//! The input is `[flags, records...]`. The volume is a small slot volume (a
//! `boot/slot` record, a `kai/blob` of several clusters, a file in the root),
//! made as xtask makes one, with `flags & 3` choosing 1, 2, 4 or 8 sectors a
//! cluster; each seven-byte record then writes 1 to 4 bytes of it:
//! `[region | (n - 1) << 4, offset (u16 LE), 4 bytes]`, where the region is
//! the boot sector, the FSInfo sector, the first 2 KiB of FAT copy 0 or 1, or
//! 64 KiB from the root directory's cluster. So a length, a chain link or a
//! directory entry is any value, anywhere the volume's own structures are.
//!
//! The promise: [`Volume::open`], [`Volume::read_file`] of `boot/slot` (at most
//! 4096 bytes), of the blob and of the names that are not files, a read through
//! each FAT copy, and [`Volume::check`] all return `Ok` or an `Err`, within
//! their limits, the same on a second try, and never write.

#![allow(dead_code)]

use crate::common::{Layout, Logged, Mem, Node, RESERVED, SECTORS, image_with, pattern};
use espfat::{SECTOR, Volume};

/// The record xtask writes (`xtask/src/image/slots.rs`), in shape.
pub const SLOT_RECORD: &[u8] =
    b"kai-slot 1\nrelease_seq 7\nepoch 1\nversion 0.1.0-dev\ncommit 0123456789ab\nchannel dev\n";
pub const BLOB_LEN: usize = 3000;
/// How far a record's offset reaches into the FATs and the data area.
const FAT_SPAN: u64 = 2048;
const DATA_SPAN: u64 = 65536;

pub const RECORD: usize = 7;

fn layout(flags: u8) -> Layout {
    let spc = 1u32 << (flags & 3);
    Layout::new(spc, SECTORS * spc)
}

/// The volume the input starts from: the root is cluster 2, `BOOT` 3, `KAI` 4,
/// `README` 5, `boot/slot` 6 and `kai/blob` 7 and on.
pub fn base(flags: u8) -> Mem {
    image_with(
        layout(flags),
        &[
            Node::Dir("BOOT", vec![Node::File("SLOT", SLOT_RECORD.to_vec())]),
            Node::Dir("KAI", vec![Node::File("BLOB", pattern(BLOB_LEN, 3))]),
            Node::File("README", pattern(100, 1)),
        ],
    )
}

/// The byte offset a record's region and offset mean in a volume of layout `l`.
fn place(l: Layout, region: u8, offset: u16) -> u64 {
    let (fat, offset) = (u64::from(l.fat_sectors), u64::from(offset));
    let sector = SECTOR as u64;
    match region % 5 {
        0 => offset % sector,
        1 => sector + offset % sector,
        2 => u64::from(RESERVED) * sector + offset % FAT_SPAN,
        3 => (u64::from(RESERVED) + fat) * sector + offset % FAT_SPAN,
        _ => (u64::from(RESERVED) + 2 * fat) * sector + offset % DATA_SPAN,
    }
}

/// A record writing `bytes` (one to four) at `offset` of `region`.
pub fn record(region: u8, offset: u16, bytes: &[u8]) -> [u8; RECORD] {
    let mut out = [0u8; RECORD];
    out[0] = region | (bytes.len() as u8 - 1) << 4;
    out[1..3].copy_from_slice(&offset.to_le_bytes());
    out[3..3 + bytes.len()].copy_from_slice(bytes);
    out
}

/// The disk an input describes.
pub fn disk(data: &[u8]) -> Option<Mem> {
    let (&flags, records) = data.split_first()?;
    let l = layout(flags);
    let mut disk = base(flags);
    for r in records.as_chunks::<RECORD>().0 {
        let n = usize::from(r[0] >> 4 & 3) + 1;
        let at = place(l, r[0] & 0xF, u16::from_le_bytes([r[1], r[2]]));
        disk.patch(at, &r[3..3 + n]);
    }
    Some(disk)
}

pub fn espfat_read(data: &[u8]) {
    let Some(disk) = disk(data) else {
        return;
    };
    let mut logged = Logged {
        disk,
        log: Vec::new(),
    };
    let room = logged.disk.size;
    if let Ok(mut volume) = Volume::open(&mut logged, 0, room) {
        let clusters = volume.geometry().clusters;
        for _ in 0..2 {
            let first = reads(&mut volume);
            // A second try gives the same, so a refusal leaves nothing behind.
            assert_eq!(first, reads(&mut volume), "a read changed the volume");
        }
        for copy in 0..3 {
            let _ = volume.read_through(copy);
            let _ = volume.read_file("boot/slot", 4096);
        }
        if let Ok(usage) = volume.check() {
            let total = u64::from(usage.named) + u64::from(usage.leaked) + u64::from(usage.bad);
            assert!(total <= u64::from(clusters), "{usage:?} of {clusters}");
        }
    }
    // The read-only mount reads FAT12, FAT16 and FAT32, and refuses to write.
    if let Ok(mut volume) = Volume::open_read_only(&mut logged, 0, room) {
        for _ in 0..2 {
            let first = reads(&mut volume);
            assert_eq!(first, reads(&mut volume), "a read changed the volume");
        }
        for copy in 0..3 {
            let _ = volume.read_through(copy);
            let _ = volume.read_file("boot/slot", 4096);
        }
        let _ = volume.check();
        assert_eq!(
            volume.replace("boot/slot", b"x"),
            Err(espfat::Error::ReadOnly)
        );
        assert_eq!(volume.reclaim(), Err(espfat::Error::ReadOnly));
    }
    assert_eq!(logged.writes(), 0, "reading wrote");
}

/// What the recovery slot reads, as sizes or refusals.
fn reads<D: espfat::Disk>(volume: &mut Volume<D>) -> Vec<Result<Vec<u8>, espfat::Error>> {
    let mut out = Vec::new();
    for (path, max) in [
        ("boot/slot", 4096),
        ("kai/blob", 1 << 16),
        ("README", 4096),
        ("boot", 4096),
        ("boot/slot/x", 4096),
        ("/nothing", 4096),
        ("", 4096),
    ] {
        let read = volume.read_file(path, max);
        if let Ok(bytes) = &read {
            assert!(bytes.len() <= max, "{path}: {} bytes", bytes.len());
        }
        out.push(read);
    }
    out
}

/// The corpus seeds: `(target, input)`: the clean volume at each cluster size,
/// then, at one sector a cluster, one with each way a chain or a directory goes round, and the other
/// refusals (a boot sector, a size, a first cluster).
pub fn seeds() -> Vec<(&'static str, Vec<u8>)> {
    let mut out = Vec::new();
    for flags in 0..4u8 {
        out.push(vec![flags]);
    }
    let fat = |cluster: u32, value: u32| record(2, (cluster * 4) as u16, &value.to_le_bytes());
    let entry = |at: u16, bytes: &[u8]| record(4, at, bytes);
    // The cluster's whole sector of entries deleted, past `.` and `..`.
    let deleted =
        |at: u16| -> Vec<[u8; RECORD]> { (0..16).map(|n| entry(at + 32 * n, &[0xE5])).collect() };
    let cases: Vec<Vec<[u8; RECORD]>> = vec![
        // The slot's chain names itself, and the blob's goes back to its start.
        vec![fat(6, 6)],
        vec![fat(8, 7)],
        vec![fat(7, 7), fat(8, 9)],
        // A chain ends early, runs on, or goes through a free or bad cluster.
        vec![fat(7, 0x0FFF_FFFF)],
        vec![fat(12, 13)],
        vec![fat(8, 0)],
        vec![fat(8, 0x0FFF_FFF7)],
        // The root names itself and holds only deleted entries.
        [fat(2, 2)].into_iter().chain(deleted(0)).collect(),
        // `boot` names itself the same way: a search for `slot` never ends.
        [fat(3, 3)].into_iter().chain(deleted(512)).collect(),
        // A directory whose chain goes back to the root.
        vec![fat(3, 2)],
        // The boot sector: a signature, a sector size, a root cluster.
        vec![record(0, 510, &[0, 0])],
        vec![record(0, 44, &[0xFF, 0xFF, 0xFF, 0x0F])],
        // A size and a first cluster in the root's entries.
        // (`boot`'s first two entries are `.` and `..`, then `slot`.)
        vec![entry(512 + 64 + 28, &[0xFF, 0xFF, 0xFF, 0xFF])],
        vec![
            entry(512 + 64 + 26, &[0xFF, 0x7F]),
            entry(512 + 64 + 20, &[0xFF, 0x7F]),
        ],
    ];
    for records in cases {
        let mut input = vec![0u8];
        for r in records {
            input.extend_from_slice(&r);
        }
        out.push(input);
    }
    out.into_iter()
        .map(|bytes| ("espfat_read", bytes))
        .collect()
}
