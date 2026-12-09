//! Where the entry point is (DSP0134 5.2): the EFI configuration table's
//! SMBIOS3_TABLE_GUID or SMBIOS_TABLE_GUID entry on a UEFI boot, or, on a
//! legacy one, an anchor on a 16-byte boundary in 0xF0000 to 0xFFFFF. Every
//! candidate is checked by [`entry_point`], and one that fails is passed
//! over for the next:
//!
//! - From the EFI table, every SMBIOS3 entry in order, then every SMBIOS
//!   (2.1) one. A table whose count runs past the bytes given is read as far
//!   as its whole entries go, at most [`MAX_EFI_ENTRIES`].
//! - From the scan, every "_SM3_" anchor first, then every "_SM_" (whose
//!   "_DMI_" at +16 [`entry_point`] checks). An anchor too near the end for
//!   its entry point is not one. The scan tries at most one candidate per
//!   boundary, 4,096 in all.
//!
//! A pointer of 0, a 2.1 entry point above 4 GiB (it is 32-bit memory), and
//! an entry point naming a table at address 0 are refused. What is found is
//! the checked [`Entry`]: the caller maps `entry.address` for
//! `entry.length` bytes and hands them to [`crate::Table::new`].

use crate::{Entry, Error, Format, entry_point};

/// Physical memory as the caller reaches it: the kernel maps on demand, the
/// tests give a buffer.
pub trait Physical {
    /// `len` bytes at `phys`, or None when they cannot be read. Fewer bytes
    /// than asked are taken for unreadable.
    fn read(&self, phys: u64, len: usize) -> Option<&[u8]>;
}

/// SMBIOS3_TABLE_GUID, F2FD1544-9794-4A2C-992E-E5BBCF20E394, as it lies in
/// memory (the first three fields little-endian).
pub const SMBIOS3_TABLE_GUID: [u8; 16] = [
    0x44, 0x15, 0xFD, 0xF2, 0x94, 0x97, 0x2C, 0x4A, 0x99, 0x2E, 0xE5, 0xBB, 0xCF, 0x20, 0xE3, 0x94,
];
/// SMBIOS_TABLE_GUID, EB9D2D31-2D88-11D3-9A16-0090273FC14D.
pub const SMBIOS_TABLE_GUID: [u8; 16] = [
    0x31, 0x2D, 0x9D, 0xEB, 0x88, 0x2D, 0xD3, 0x11, 0x9A, 0x16, 0x00, 0x90, 0x27, 0x3F, 0xC1, 0x4D,
];
/// One EFI_CONFIGURATION_TABLE entry on x86-64: a GUID and a pointer.
pub const EFI_ENTRY: usize = 24;
/// The most EFI configuration entries read.
pub const MAX_EFI_ENTRIES: usize = 1024;
/// The legacy scan's range, and its step.
pub const SCAN_START: u64 = 0xF_0000;
pub const SCAN_LEN: usize = 0x1_0000;
pub const SCAN_STEP: usize = 16;
/// Bytes read at an entry point from the EFI table: the 2.1 one is 31, the
/// 3.0 one 24 (a longer one says so in its length byte, up to this).
pub const ENTRY_READ: usize = 32;

/// Where the entry point was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Efi3,
    Efi21,
    Scan3,
    Scan21,
}

/// A checked entry point and where it lies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    pub entry: Entry,
    /// The entry point's own physical address.
    pub at: u64,
    pub source: Source,
}

/// Why one candidate was passed over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reject {
    /// An EFI entry whose pointer is 0.
    NullPointer,
    /// A 2.1 entry point above 4 GiB.
    AboveFourGiB(u64),
    /// Its bytes could not be read.
    Unreadable(u64),
    /// [`entry_point`] refused it.
    Entry(Error),
    /// It names a table at address 0.
    NoTable,
}

/// No entry point: how many candidates were passed over, and why the last
/// was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Missed {
    pub rejected: u32,
    pub last: Option<Reject>,
}

impl Missed {
    fn note(&mut self, why: Reject) {
        self.rejected = self.rejected.saturating_add(1);
        self.last = Some(why);
    }
}

/// `bytes` as `entry_point` reads them, refused when they name no table.
fn checked(bytes: &[u8]) -> Result<Entry, Reject> {
    let entry = entry_point(bytes).map_err(Reject::Entry)?;
    match entry.address {
        0 => Err(Reject::NoTable),
        _ => Ok(entry),
    }
}

/// The entry point in the EFI configuration table `config` (the bytes of its
/// `count` entries, as mapped): an SMBIOS3 one if any checks, else an
/// SMBIOS one.
pub fn from_efi(config: &[u8], count: usize, memory: &impl Physical) -> Result<Found, Missed> {
    let (whole, _) = config.as_chunks::<EFI_ENTRY>();
    let entries = whole.iter().take(count.min(MAX_EFI_ENTRIES));
    let mut missed = Missed {
        rejected: 0,
        last: None,
    };
    for (guid, source) in [
        (SMBIOS3_TABLE_GUID, Source::Efi3),
        (SMBIOS_TABLE_GUID, Source::Efi21),
    ] {
        for entry in entries.clone().filter(|e| e[..16] == guid) {
            let mut pointer = [0u8; 8];
            pointer.copy_from_slice(&entry[16..24]);
            let at = u64::from_le_bytes(pointer);
            match candidate(at, source, memory) {
                Ok(found) => return Ok(found),
                Err(why) => missed.note(why),
            }
        }
    }
    Err(missed)
}

fn candidate(at: u64, source: Source, memory: &impl Physical) -> Result<Found, Reject> {
    if at == 0 {
        return Err(Reject::NullPointer);
    }
    if source == Source::Efi21 && at > u64::from(u32::MAX) {
        return Err(Reject::AboveFourGiB(at));
    }
    let bytes = memory
        .read(at, ENTRY_READ)
        .filter(|b| b.len() == ENTRY_READ)
        .ok_or(Reject::Unreadable(at))?;
    let entry = checked(bytes)?;
    // The GUID names the format: an SMBIOS3 pointer at a "_SM_" entry point
    // (or the other way round) is the firmware's mistake, taken as written.
    Ok(Found { entry, at, source })
}

/// The legacy scan of 0xF0000 to 0xFFFFF: every "_SM3_" anchor first, then
/// every "_SM_" one, the first that checks.
pub fn scan(memory: &impl Physical) -> Result<Found, Missed> {
    let mut missed = Missed {
        rejected: 0,
        last: None,
    };
    let Some(region) = memory
        .read(SCAN_START, SCAN_LEN)
        .filter(|r| r.len() == SCAN_LEN)
    else {
        missed.note(Reject::Unreadable(SCAN_START));
        return Err(missed);
    };
    for (anchor, source) in [
        (&b"_SM3_"[..], Source::Scan3),
        (&b"_SM_"[..], Source::Scan21),
    ] {
        for offset in (0..SCAN_LEN).step_by(SCAN_STEP) {
            let bytes = &region[offset..];
            if !bytes.starts_with(anchor) {
                continue;
            }
            match checked(bytes) {
                // "_SM3_" starts with "_SM", not "_SM_": the passes do not overlap.
                Ok(entry) => {
                    let found = Found {
                        entry,
                        at: SCAN_START + offset as u64,
                        source,
                    };
                    return Ok(found);
                }
                Err(why) => missed.note(why),
            }
        }
    }
    Err(missed)
}

/// The entry point: from the EFI configuration table when the boot gave one
/// (`config` and its count), else by the legacy scan.
pub fn find(efi: Option<(&[u8], usize)>, memory: &impl Physical) -> Result<Found, Missed> {
    match efi {
        Some((config, count)) => from_efi(config, count, memory),
        None => scan(memory),
    }
}

impl Found {
    /// Whether the table is the 3.0 kind.
    pub fn v3(&self) -> bool {
        self.entry.format == Format::V30
    }
}
