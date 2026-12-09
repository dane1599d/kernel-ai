//! Finding the entry point: from an EFI configuration table and by the
//! legacy scan, over fake physical memory, with the hostile cases of each.

mod common;

use common::{entry3, entry21};
use smbios::find::{
    EFI_ENTRY, Found, MAX_EFI_ENTRIES, Missed, Physical, Reject, SCAN_LEN, SCAN_START,
    SMBIOS_TABLE_GUID, SMBIOS3_TABLE_GUID, Source, find, from_efi, scan,
};
use smbios::{Error, Format, entry_point};
use std::cell::Cell;

/// Physical memory from 0 to 1 MiB, plus one page at 6 GiB; reads counted.
struct Memory {
    low: Vec<u8>,
    high: Vec<u8>,
    reads: Cell<u32>,
}

const HIGH: u64 = 6 << 30;

impl Memory {
    fn new() -> Self {
        Memory {
            // 1 MiB and a page: an entry point may run past 0xFFFFF.
            low: vec![0; (1 << 20) + 4096],
            high: vec![0; 4096],
            reads: Cell::new(0),
        }
    }

    fn put(&mut self, at: u64, bytes: &[u8]) {
        let (buffer, offset) = match at >= HIGH {
            true => (&mut self.high, (at - HIGH) as usize),
            false => (&mut self.low, at as usize),
        };
        buffer[offset..offset + bytes.len()].copy_from_slice(bytes);
    }
}

impl Physical for Memory {
    fn read(&self, phys: u64, len: usize) -> Option<&[u8]> {
        self.reads.set(self.reads.get() + 1);
        let (buffer, offset) = match phys >= HIGH {
            true => (&self.high, phys.checked_sub(HIGH)? as usize),
            false => (&self.low, usize::try_from(phys).ok()?),
        };
        let end = offset.checked_add(len)?.min(buffer.len());
        buffer.get(offset..end)
    }
}

fn efi(entries: &[([u8; 16], u64)]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for (guid, pointer) in entries {
        bytes.extend(guid);
        bytes.extend(pointer.to_le_bytes());
    }
    bytes
}

/// A GUID that is neither of SMBIOS's: the ACPI 2.0 table's.
const ACPI20: [u8; 16] = [
    0x71, 0xE8, 0x68, 0x88, 0xF1, 0xE4, 0xD3, 0x11, 0xBC, 0x22, 0x00, 0x80, 0xC7, 0x3C, 0x88, 0x81,
];

fn found(result: Result<Found, Missed>) -> Found {
    result.unwrap_or_else(|missed| panic!("not found: {missed:?}"))
}

#[test]
fn the_guids_are_the_spec_s() {
    // F2FD1544-9794-4A2C-992E-E5BBCF20E394 and EB9D2D31-2D88-11D3-9A16-0090273FC14D.
    assert_eq!(&SMBIOS3_TABLE_GUID[..4], &0xF2FD_1544u32.to_le_bytes());
    assert_eq!(&SMBIOS3_TABLE_GUID[4..8], &[0x94, 0x97, 0x2C, 0x4A]);
    assert_eq!(&SMBIOS_TABLE_GUID[..4], &0xEB9D_2D31u32.to_le_bytes());
    assert_eq!(
        &SMBIOS_TABLE_GUID[8..],
        &[0x9A, 0x16, 0x00, 0x90, 0x27, 0x3F, 0xC1, 0x4D]
    );
}

#[test]
fn smbios3_is_taken_over_smbios_from_the_efi_table() {
    let mut memory = Memory::new();
    memory.put(0x7_0000, &entry21(2, 8, 0x400, 20, 0x7_1000));
    memory.put(0x7_2000, &entry3(3, 7, 0x2000, 0x7_3000));
    // The 2.1 GUID first in the table: the 3.0 one still wins.
    let config = efi(&[
        (ACPI20, 0x9_0000),
        (SMBIOS_TABLE_GUID, 0x7_0000),
        (SMBIOS3_TABLE_GUID, 0x7_2000),
    ]);
    let hit = found(from_efi(&config, 3, &memory));
    assert_eq!((hit.source, hit.at), (Source::Efi3, 0x7_2000));
    assert_eq!((hit.entry.address, hit.entry.length), (0x7_3000, 0x2000));
    assert!(hit.v3());
    // Without it, the 2.1 one.
    let config = efi(&[(ACPI20, 0x9_0000), (SMBIOS_TABLE_GUID, 0x7_0000)]);
    let hit = found(find(Some((&config, 2)), &memory));
    assert_eq!((hit.source, hit.entry.address), (Source::Efi21, 0x7_1000));
    assert_eq!(hit.entry.format, Format::V21 { count: 20 });
    // Neither: not found, nothing tried.
    let config = efi(&[(ACPI20, 0x9_0000)]);
    assert_eq!(
        from_efi(&config, 1, &memory),
        Err(Missed {
            rejected: 0,
            last: None
        })
    );
}

#[test]
fn a_table_count_past_the_bytes_given_reads_the_whole_entries_there() {
    let mut memory = Memory::new();
    memory.put(0x7_2000, &entry3(3, 7, 0x2000, 0x7_3000));
    let config = efi(&[(ACPI20, 1), (SMBIOS3_TABLE_GUID, 0x7_2000)]);
    // A count of a million over two entries, and a half entry after them.
    let mut ragged = config.clone();
    ragged.extend(&SMBIOS_TABLE_GUID[..10]);
    assert_eq!(found(from_efi(&ragged, 1_000_000, &memory)).at, 0x7_2000);
    // A count of 1 stops before the SMBIOS entry.
    assert!(from_efi(&config, 1, &memory).is_err());
    // An entry past MAX_EFI_ENTRIES is not read.
    let mut long = efi(&vec![(ACPI20, 1); MAX_EFI_ENTRIES]);
    long.extend(efi(&[(SMBIOS3_TABLE_GUID, 0x7_2000)]));
    assert_eq!(long.len(), (MAX_EFI_ENTRIES + 1) * EFI_ENTRY);
    assert!(from_efi(&long, usize::MAX, &memory).is_err());
    assert_eq!(from_efi(&[], usize::MAX, &memory).unwrap_err().rejected, 0);
}

#[test]
fn of_two_smbios3_entries_the_first_that_checks_is_taken() {
    let mut memory = Memory::new();
    memory.put(0x7_2000, &entry3(3, 7, 0x2000, 0x7_3000));
    memory.put(0x7_4000, &entry3(3, 8, 0x1000, 0x7_5000));
    let both = efi(&[
        (SMBIOS3_TABLE_GUID, 0x7_2000),
        (SMBIOS3_TABLE_GUID, 0x7_4000),
    ]);
    assert_eq!(found(from_efi(&both, 2, &memory)).at, 0x7_2000);
    // The first one's checksum broken: the second.
    memory.low[0x7_2000 + 9] ^= 0xFF;
    let hit = found(from_efi(&both, 2, &memory));
    assert_eq!((hit.at, hit.entry.minor), (0x7_4000, 8));
    // Both broken: the 2.1 one is tried after them, and its miss counted.
    memory.low[0x7_4000 + 9] ^= 0xFF;
    let missed = from_efi(&both, 2, &memory).unwrap_err();
    assert_eq!(missed.rejected, 2);
    assert_eq!(missed.last, Some(Reject::Entry(Error::BadChecksum)));
}

#[test]
fn a_pointer_of_0_or_a_2_1_entry_above_4_gib_is_refused() {
    let mut memory = Memory::new();
    memory.put(HIGH, &entry21(2, 8, 0x400, 20, 0x7_1000));
    memory.put(HIGH + 0x100, &entry3(3, 7, 0x2000, HIGH + 0x200));
    let missed = |config: &[u8], count| from_efi(config, count, &memory).unwrap_err();
    assert_eq!(
        missed(&efi(&[(SMBIOS_TABLE_GUID, 0)]), 1).last,
        Some(Reject::NullPointer)
    );
    assert_eq!(
        missed(&efi(&[(SMBIOS3_TABLE_GUID, 0)]), 1).last,
        Some(Reject::NullPointer)
    );
    // A 2.1 entry point is 32-bit memory: not read above 4 GiB.
    let reads = memory.reads.get();
    assert_eq!(
        missed(&efi(&[(SMBIOS_TABLE_GUID, HIGH)]), 1).last,
        Some(Reject::AboveFourGiB(HIGH))
    );
    assert_eq!(memory.reads.get(), reads, "nothing read");
    // A 3.0 one may be there, and its table too.
    let hit = found(from_efi(
        &efi(&[(SMBIOS3_TABLE_GUID, HIGH + 0x100)]),
        1,
        &memory,
    ));
    assert_eq!(hit.entry.address, HIGH + 0x200);
    // An entry point naming a table at 0, and one that cannot be read.
    let mut memory = Memory::new();
    memory.put(0x7_0000, &entry21(2, 8, 0x400, 20, 0));
    memory.put(0x7_2000, &entry3(3, 7, 0x2000, 0));
    for (guid, at) in [
        (SMBIOS_TABLE_GUID, 0x7_0000),
        (SMBIOS3_TABLE_GUID, 0x7_2000),
    ] {
        let missed = from_efi(&efi(&[(guid, at)]), 1, &memory).unwrap_err();
        assert_eq!(missed.last, Some(Reject::NoTable));
    }
    let far = 0xFFFF_FFF0;
    let missed = from_efi(&efi(&[(SMBIOS_TABLE_GUID, far)]), 1, &memory).unwrap_err();
    assert_eq!(missed.last, Some(Reject::Unreadable(far)));
}

#[test]
fn the_scan_takes_sm3_over_sm_and_reports_where() {
    let mut memory = Memory::new();
    memory.put(0xF_5A30, &entry21(2, 8, 0x400, 20, 0xE_0000));
    memory.put(0xF_9000, &entry3(3, 2, 0x1000, 0xE_8000));
    let hit = found(scan(&memory));
    assert_eq!((hit.source, hit.at), (Source::Scan3, 0xF_9000));
    let hit = found(find(None, &memory));
    assert_eq!(hit.source, Source::Scan3);
    // Without the 3.0 one, the 2.1 one.
    memory.put(0xF_9000, &[0; 24]);
    let hit = found(scan(&memory));
    assert_eq!(
        (hit.source, hit.at, hit.entry.address),
        (Source::Scan21, 0xF_5A30, 0xE_0000)
    );
    // Off a 16-byte boundary, an anchor is not looked at.
    let mut memory = Memory::new();
    memory.put(0xF_5A38, &entry21(2, 8, 0x400, 20, 0xE_0000));
    assert!(scan(&memory).is_err());
}

#[test]
fn a_bad_anchor_is_passed_over_and_the_scan_goes_on() {
    let mut memory = Memory::new();
    // A "_SM3_" whose checksum fails, then a good "_SM_" further on.
    let mut broken = entry3(3, 7, 0x2000, 0xE_8000);
    broken[9] ^= 1;
    memory.put(0xF_0000, &broken);
    memory.put(0xF_8000, &entry21(2, 8, 0x400, 20, 0xE_0000));
    let hit = found(scan(&memory));
    assert_eq!((hit.source, hit.at), (Source::Scan21, 0xF_8000));
    // A "_SM_" with no "_DMI_" at +16, then a good one.
    let mut memory = Memory::new();
    let mut no_dmi = entry21(2, 8, 0x400, 20, 0xE_0000);
    no_dmi[0x10..0x15].copy_from_slice(b"_XYZ_");
    // Its own checksum fixed again: only the missing "_DMI_" is wrong.
    no_dmi[4] = 0;
    let sum = no_dmi[..0x1F].iter().fold(0u8, |s, b| s.wrapping_add(*b));
    no_dmi[4] = 0u8.wrapping_sub(sum);
    memory.put(0xF_1000, &no_dmi);
    memory.put(0xF_1100, &entry21(2, 7, 0x300, 10, 0xE_4000));
    let hit = found(scan(&memory));
    assert_eq!((hit.at, hit.entry.address), (0xF_1100, 0xE_4000));
    // Alone, it is refused for its intermediate part.
    let mut memory = Memory::new();
    memory.put(0xF_1000, &no_dmi);
    let missed = scan(&memory).unwrap_err();
    assert_eq!(
        missed,
        Missed {
            rejected: 1,
            last: Some(Reject::Entry(Error::BadIntermediate))
        }
    );
}

#[test]
fn an_anchor_in_the_last_16_bytes_is_not_read_past_the_range() {
    let last = SCAN_START + SCAN_LEN as u64 - 16;
    for anchor in [&b"_SM3_"[..], b"_SM_"] {
        let mut memory = Memory::new();
        memory.put(last, anchor);
        // The memory after the range holds the rest of a good entry point:
        // the scan must not see it.
        let rest = match anchor.len() {
            5 => entry3(3, 7, 0x2000, 0xE_8000),
            _ => entry21(2, 8, 0x400, 20, 0xE_0000),
        };
        memory.put(last, &rest);
        let missed = scan(&memory).unwrap_err();
        assert_eq!(missed.rejected, 1, "{anchor:?}");
        assert!(matches!(
            missed.last,
            Some(Reject::Entry(Error::BadEntryLength(_)))
        ));
        // The same entry point a boundary earlier, whole in the range, is found.
        let earlier = last - 16;
        assert!(entry_point(&rest).is_ok());
        memory.put(last, &[0; 16]);
        memory.put(earlier, &rest[..32.min(rest.len())]);
        assert_eq!(found(scan(&memory)).at, earlier, "{anchor:?}");
    }
}

#[test]
fn four_thousand_false_anchors_are_bounded() {
    // Every boundary holds an anchor that fails: one try each, one read.
    for anchor in [&b"_SM3_"[..], b"_SM_"] {
        let mut memory = Memory::new();
        for offset in (0..SCAN_LEN).step_by(16) {
            memory.put(SCAN_START + offset as u64, anchor);
        }
        let missed = scan(&memory).unwrap_err();
        assert_eq!(missed.rejected, 4096, "{anchor:?}");
        assert_eq!(memory.reads.get(), 1, "the range is read once");
    }
}

#[test]
fn an_unreadable_range_is_reported() {
    struct Nothing;
    impl Physical for Nothing {
        fn read(&self, _: u64, _: usize) -> Option<&[u8]> {
            None
        }
    }
    let missed = scan(&Nothing).unwrap_err();
    assert_eq!(missed.last, Some(Reject::Unreadable(SCAN_START)));
    // A short read is unreadable too.
    struct Short(Vec<u8>);
    impl Physical for Short {
        fn read(&self, _: u64, _: usize) -> Option<&[u8]> {
            Some(&self.0)
        }
    }
    let short = Short(vec![0; 100]);
    assert_eq!(
        scan(&short).unwrap_err().last,
        Some(Reject::Unreadable(SCAN_START))
    );
    let config = efi(&[(SMBIOS3_TABLE_GUID, 0x7_2000)]);
    assert_eq!(
        from_efi(&config, 1, &short).unwrap_err().last,
        Some(Reject::Unreadable(0x7_2000))
    );
}
