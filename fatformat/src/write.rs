//! Writing the volume: the sectors, in the order the crate's docs give.

use crate::layout::{FATS, Layout, plan, plan_aligned};
use crate::{BlockDev, Error, MAX_SECTOR};

/// What the caller decides about the volume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options<'a> {
    /// The volume serial number (BS_VolID).
    pub serial: u32,
    /// The volume label: up to 11 bytes of upper-case letters, digits, space
    /// and ``!#$%&'()-@^_`{}~``, not starting with a space. `None` is
    /// `NO NAME    `.
    pub label: Option<&'a str>,
    /// The partition's first sector on its disk (BPB_HiddSec).
    pub hidden: u32,
    /// Round the reserved sectors up so that the data area starts on a multiple
    /// of `max(cluster size, 4 KiB)` from the start of the disk
    /// ([`plan_aligned`]), so clusters do not straddle a flash page. `false`
    /// keeps fatgen103's 32 reserved sectors.
    pub align_data: bool,
}

/// `label` as the 11 bytes of the boot sector and the root entry, or an error.
pub(crate) fn label11(label: &str) -> Result<[u8; 11], Error> {
    let b = label.as_bytes();
    let ok =
        |c: u8| c.is_ascii_uppercase() || c.is_ascii_digit() || b" !#$%&'()-@^_`{}~".contains(&c);
    if b.len() > 11 || b.first() == Some(&b' ') || !b.iter().all(|&c| ok(c)) {
        return Err(Error::BadLabel);
    }
    let mut out = [b' '; 11];
    out[..b.len()].copy_from_slice(b);
    Ok(out)
}

pub(crate) fn put_u16(s: &mut [u8], at: usize, v: u16) {
    s[at..at + 2].copy_from_slice(&v.to_le_bytes());
}

pub(crate) fn put_u32(s: &mut [u8], at: usize, v: u32) {
    s[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

/// The boot sector, in `s` (one sector, zeroed before).
fn boot_sector(s: &mut [u8], l: &Layout, o: &Options<'_>, label: &[u8; 11]) {
    s[..3].copy_from_slice(&[0xEB, 0x58, 0x90]);
    s[3..11].copy_from_slice(b"MSWIN4.1");
    put_u16(s, 11, l.sector_size as u16);
    s[13] = l.sectors_per_cluster as u8;
    put_u16(s, 14, l.reserved as u16);
    s[16] = FATS as u8;
    // BPB_RootEntCnt, BPB_TotSec16 and BPB_FATSz16 are 0 on FAT32.
    s[21] = 0xF8;
    put_u16(s, 24, 63);
    put_u16(s, 26, 255);
    put_u32(s, 28, o.hidden);
    put_u32(s, 32, l.sectors);
    put_u32(s, 36, l.fat_sectors);
    // BPB_ExtFlags 0: mirrored. BPB_FSVer 0.
    put_u32(s, 44, 2);
    put_u16(s, 48, 1);
    put_u16(s, 50, 6);
    s[64] = 0x80;
    s[66] = 0x29;
    put_u32(s, 67, o.serial);
    s[71..82].copy_from_slice(label);
    s[82..90].copy_from_slice(b"FAT32   ");
    boot_code(s, 0x5A);
    sign(s);
}

/// [`STUB`] at `at` (where the jump at 0 lands: 0x5A on FAT32, 0x3E on FAT16)
/// with its SI pointing at [`MESSAGE`], which follows it, as loaded at
/// 0000:7C00.
pub(crate) fn boot_code(s: &mut [u8], at: usize) {
    let msg = at + STUB.len();
    s[at..msg].copy_from_slice(&STUB);
    s[at + 6..at + 8].copy_from_slice(&(0x7C00 + msg as u16).to_le_bytes());
    s[msg..msg + MESSAGE.len()].copy_from_slice(MESSAGE);
}

/// The boot code, which [`boot_code`] places where the jump at 0 lands (0x5A
/// on FAT32, 0x3E on FAT16) and points at its message; 16-bit x86, for a boot
/// sector loaded at 0000:7C00 (the BIOS's address; DS and DF are set here, not
/// assumed): print the
/// message that follows it, wait for a key, and call int 18h (boot failure: the
/// BIOS goes on to the next device). Without it a legacy BIOS would run the
/// zeros of an unwritten boot area.
const STUB: [u8; 32] = [
    0xFC, // cld
    0x31, 0xC0, // xor ax, ax
    0x8E, 0xD8, // mov ds, ax
    0xBE, 0x7A, 0x7C, // mov si, 0x7C7A (the message: 0x5A + 32 on FAT32; boot_code sets it)
    0xAC, // lodsb
    0x22, 0xC0, // and al, al
    0x74, 0x0B, // jz key
    0x56, // push si
    0xB4, 0x0E, // mov ah, 0x0E
    0xBB, 0x07, 0x00, // mov bx, 7
    0xCD, 0x10, // int 10h
    0x5E, // pop si
    0xEB, 0xF0, // jmp lodsb
    0x32, 0xE4, // key: xor ah, ah
    0xCD, 0x16, // int 16h (wait for a key)
    0xCD, 0x18, // int 18h (try the next boot device)
    0xEB, 0xFE, // jmp $
];

/// What the stub prints (NUL-terminated).
const MESSAGE: &[u8] = b"\r\nNot bootable. Press a key.\r\n\0";

/// The 0xAA55 signature at bytes 510 and 511 (and at the end of a larger sector).
pub(crate) fn sign(s: &mut [u8]) {
    s[510] = 0x55;
    s[511] = 0xAA;
    let n = s.len();
    s[n - 2] = 0x55;
    s[n - 1] = 0xAA;
}

fn fs_info(s: &mut [u8], l: &Layout) {
    put_u32(s, 0, 0x4161_5252);
    put_u32(s, 484, 0x6141_7272);
    // The root is the one cluster in use.
    put_u32(s, 488, l.clusters - 1);
    put_u32(s, 492, 3);
    put_u32(s, 508, 0xAA55_0000);
}

/// The third boot sector, which has only a trailing signature.
fn third_sector(s: &mut [u8]) {
    put_u32(s, 508, 0xAA55_0000);
}

/// Bytes zeroed at the end of the partition: NTFS keeps a backup boot sector
/// in the last sector, md (0.90 and 1.0) its superblock in the last 64 to 128
/// KiB, and ZFS its last two labels (256 KiB each) just below the end rounded
/// down to 256 KiB, so within the last 768 KiB whatever the size. The two ZFS
/// labels at the start are not cleared.
pub const TAIL_BYTES: u64 = 768 * 1024;

/// Formats the whole of `dev` as FAT32: see the crate's docs for the layout and
/// for what a power cut leaves. The device's sector size and size decide the
/// layout ([`plan`], or [`plan_aligned`] with `align_data`); no write reaches
/// past `dev.sectors()`.
pub fn format<D: BlockDev>(dev: &mut D, o: &Options<'_>) -> Result<Layout, Error> {
    let l = if o.align_data {
        plan_aligned(dev.sector_size(), dev.sectors(), o.hidden)?
    } else {
        plan(dev.sector_size(), dev.sectors())?
    };
    // An empty label is none, as Windows has it.
    let label = o.label.filter(|l| !l.is_empty()).map(label11).transpose()?;
    if dev.sector_size() != l.sector_size as usize || dev.sectors() != u64::from(l.sectors) {
        return Err(Error::DeviceMismatch);
    }
    let ss = l.sector_size as usize;
    debug_assert!(ss <= MAX_SECTOR);
    let mut buf = [0u8; MAX_SECTOR];
    let end = u64::from(l.sectors);
    let put = |dev: &mut D, lba: u64, data: &[u8]| -> Result<(), Error> {
        // The one place that writes: never outside the volume.
        match lba < end {
            true => Ok(dev.write(lba, data)?),
            false => Err(Error::Overflow),
        }
    };

    // 1. The last sector zeroed, on its own and durable before sector 0's
    //    zeros: NTFS keeps its backup boot sector there, which ntfs.sys mounts
    //    the volume by when sector 0 is not NTFS, so it must be gone before
    //    sector 0 is. No FAT12, FAT16, FAT32, exFAT or ext volume keeps
    //    anything it is found by there.
    put(dev, end - 1, &buf[..ss])?;
    dev.flush()?;

    // 2. The primary boot sector zeroed, on its own and durable before any
    //    other write but the last sector's: an older FAT12 or FAT16 volume's
    //    first FAT is in reserved sectors 1 and up, and its boot sector must
    //    be gone before they change.
    put(dev, 0, &buf[..ss])?;
    dev.flush()?;

    // 3. The rest of what an older file system is found by other than the
    //    primary boot sector, zeroed: the rest of the end of the partition (md
    //    and ZFS labels) and reserved sectors 1 and up (the backup boot
    //    sector, exFAT's backup region, the ext superblock); flushed before
    //    step 4, so that nothing of the new volume lands beside a backup that a
    //    driver would use in the primary's place.
    let tail = TAIL_BYTES / ss as u64;
    for lba in end - tail..end - 1 {
        put(dev, lba, &buf[..ss])?;
    }
    for lba in 1..u64::from(l.reserved) {
        put(dev, lba, &buf[..ss])?;
    }
    dev.flush()?;

    // 4. Everything but the boot sector and its backup.
    for lba in [1u64, 2, 7, 8] {
        buf[..ss].fill(0);
        match lba {
            1 | 7 => fs_info(&mut buf[..ss], &l),
            _ => third_sector(&mut buf[..ss]),
        }
        put(dev, lba, &buf[..ss])?;
    }
    for copy in 0..FATS {
        let start = l.fat_start(copy);
        for n in 0..u64::from(l.fat_sectors) {
            buf[..ss].fill(0);
            if n == 0 {
                // Entries 0 and 1 (the media byte and the end mark), and the
                // root's cluster 2: one cluster, so an end mark.
                put_u32(&mut buf, 0, 0x0FFF_FFF8);
                put_u32(&mut buf, 4, 0x0FFF_FFFF);
                put_u32(&mut buf, 8, 0x0FFF_FFFF);
            }
            put(dev, start + n, &buf[..ss])?;
        }
    }
    let root = l.data_start();
    for n in 0..u64::from(l.sectors_per_cluster) {
        buf[..ss].fill(0);
        if let (0, Some(label)) = (n, &label) {
            // The volume label: an entry with attribute 0x08.
            buf[..11].copy_from_slice(label);
            buf[11] = 0x08;
        }
        put(dev, root + n, &buf[..ss])?;
    }
    dev.flush()?;

    // 5. The boot sector.
    buf[..ss].fill(0);
    boot_sector(&mut buf[..ss], &l, o, &label.unwrap_or(*b"NO NAME    "));
    put(dev, 0, &buf[..ss])?;
    dev.flush()?;

    // 6. Its backup.
    put(dev, 6, &buf[..ss])?;
    dev.flush()?;
    Ok(l)
}
