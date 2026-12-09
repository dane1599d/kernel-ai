//! Firmware that lies: each case ends in a named error, never a panic, a
//! read past the bytes given, or a walk that does not end.

mod common;

use common::{board, end, entry3, entry21, structure};
use smbios::types::{Baseboard, Bios, MemoryDevice, Processor};
use smbios::{Entry, Error, Format, MAX_STRINGS, MAX_STRUCTURES, MAX_TABLE, Table, entry_point};

fn entry(length: u32) -> Entry {
    entry_point(&entry3(3, 7, length, 0x8_8000)).unwrap()
}

/// The walk's error, or None when it reached the end cleanly.
fn walk(bytes: &[u8]) -> Option<Error> {
    let table = Table::new(&entry(bytes.len() as u32), bytes).unwrap();
    table.structures().find_map(Result::err)
}

#[test]
fn bad_checksums_and_anchors_are_refused() {
    let mut three = entry3(3, 7, 100, 0x1000);
    three[20] ^= 1;
    assert_eq!(entry_point(&three), Err(Error::BadChecksum));
    let mut two = entry21(2, 8, 100, 3, 0x1000);
    two[0x18] ^= 1;
    // The changed byte is in both sums: the intermediate's is checked after.
    assert_eq!(entry_point(&two), Err(Error::BadChecksum));
    let mut two = entry21(2, 8, 100, 3, 0x1000);
    two[0x12] = b'X';
    two[4] = two[4].wrapping_sub(b'X'.wrapping_sub(b'M'));
    assert_eq!(entry_point(&two), Err(Error::BadIntermediate));
    assert_eq!(entry_point(b"_SM4_ not an anchor"), Err(Error::BadAnchor));
    assert_eq!(entry_point(&[]), Err(Error::BadAnchor));
}

#[test]
fn entry_points_of_the_wrong_length_or_revision_are_refused() {
    let mut short = entry3(3, 7, 100, 0x1000);
    short[6] = 0x17;
    assert_eq!(entry_point(&short), Err(Error::BadEntryLength(0x17)));
    let long = entry3(3, 7, 100, 0x1000);
    let mut claims = long.clone();
    claims[6] = 0x40;
    assert_eq!(
        entry_point(&claims),
        Err(Error::BadEntryLength(0x40)),
        "past the bytes given"
    );
    assert_eq!(entry_point(&long[..6]), Err(Error::BadEntryLength(0)));
    let mut revision = entry3(3, 7, 100, 0x1000);
    revision[10] = 2;
    revision[5] = revision[5].wrapping_sub(1);
    assert_eq!(entry_point(&revision), Err(Error::BadEntryRevision(2)));
    let two = entry21(2, 8, 100, 3, 0x1000);
    assert_eq!(entry_point(&two[..30]), Err(Error::BadEntryLength(31)));
}

#[test]
fn a_2_1_entry_point_takes_2_x_and_3_x_tables_and_refuses_below() {
    // "_SM_" in front of a 3.x table is legal and common (EDK2, CSM).
    let three = entry_point(&entry21(3, 4, 100, 3, 0x1000)).unwrap();
    assert_eq!(
        (three.format, three.major, three.minor),
        (Format::V21 { count: 3 }, 3, 4)
    );
    assert_eq!(
        entry_point(&entry21(1, 0, 100, 3, 0x1000)),
        Err(Error::VersionMismatch { major: 1, minor: 0 })
    );
    assert_eq!(
        entry_point(&entry3(2, 8, 100, 0x1000)),
        Err(Error::VersionMismatch { major: 2, minor: 8 })
    );
}

#[test]
fn a_2_1_entry_point_must_be_31_bytes_whatever_its_length_byte() {
    // Length byte 0x1E, the common mistake, checksummed over 30 bytes.
    let mut e = entry21(2, 8, 100, 3, 0x1000);
    e[5] = 0x1E;
    e[4] = 0;
    let sum = e[..0x1E].iter().fold(0u8, |s, b| s.wrapping_add(*b));
    e[4] = 0u8.wrapping_sub(sum);
    assert_eq!(
        entry_point(&e[..30]),
        Err(Error::BadEntryLength(0x1E)),
        "30 bytes"
    );
    assert!(entry_point(&e[..31]).is_ok(), "31 bytes");
    assert_eq!(
        entry_point(&entry21(2, 8, 100, 3, 0x1000)[..30]),
        Err(Error::BadEntryLength(31))
    );
}

#[test]
fn a_2_1_table_past_the_mapped_area_is_refused_and_a_3_0_one_walks_what_there_is() {
    let bytes = board();
    let two = entry_point(&entry21(2, 8, bytes.len() as u16 + 1, 9, 0xF_0000)).unwrap();
    assert_eq!(
        Table::new(&two, &bytes).err(),
        Some(Error::PastMapped {
            length: bytes.len() as u64 + 1,
            mapped: bytes.len()
        })
    );
    // A 3.0 length is a maximum: 4 GiB, a bit over, or 1 MiB + 1 walk the
    // bytes mapped, to the end.
    for length in [u32::MAX, bytes.len() as u32 + 1, MAX_TABLE as u32 + 1] {
        let table = Table::new(&entry(length), &bytes).unwrap();
        assert_eq!(table.structures().count(), 8, "{length}");
        assert!(table.structures().all(|s| s.is_ok()));
    }
    // And the least of the three: a maximum shorter than the table cuts it.
    let table = Table::new(&entry(40), &bytes).unwrap();
    assert!(table.structures().any(|s| s.is_err()));
    // Past MAX_TABLE nothing is walked: a string that runs past it is cut
    // there, unterminated, though the table mapped goes on to its end.
    let mut big = bytes.clone();
    let at = bytes.len() - end().len();
    big.truncate(at);
    let long = "x".repeat(MAX_TABLE);
    big.extend(structure(0x82, 0, &[], &[&long]));
    big.extend(end());
    let table = Table::new(&entry(u32::MAX), &big).unwrap();
    assert_eq!(
        table.structures().last(),
        Some(Err(Error::Unterminated { at }))
    );
    let whole = Table::new(&entry(u32::MAX), &big[..at]).unwrap();
    assert_eq!(whole.structures().last(), Some(Err(Error::MissingEnd)));
}

#[test]
fn structure_lengths_under_4_or_past_the_table_are_refused() {
    for length in [0u8, 1, 3] {
        let mut t = board();
        t[1] = length;
        assert_eq!(walk(&t), Some(Error::BadLength { at: 0, length }));
    }
    // The firmware structure claims 255 bytes in a table shorter than that.
    let mut t = structure(0, 0, &[0; 20], &[]);
    t[1] = 0xFF;
    t.extend(end());
    assert_eq!(walk(&t), Some(Error::PastTable { at: 0 }));
    // A header cut short by the table's end.
    let mut t = structure(1, 1, &[], &[]);
    t.extend([2, 4]);
    assert_eq!(walk(&t), Some(Error::ShortHeader { at: 6 }));
}

#[test]
fn string_sets_with_no_double_nul_are_refused() {
    // The set runs to the table's end.
    let mut t = vec![2, 5, 0, 0, 1];
    t.extend(b"Acme");
    assert_eq!(walk(&t), Some(Error::Unterminated { at: 0 }));
    let mut t = vec![2, 5, 0, 0, 1];
    t.extend(b"Acme\0");
    assert_eq!(
        walk(&t),
        Some(Error::Unterminated { at: 0 }),
        "one NUL, then the end"
    );
    // No strings, and a lone NUL where two belong.
    let t = vec![2, 4, 0, 0, 0];
    assert_eq!(walk(&t), Some(Error::Unterminated { at: 0 }));
    let mut t = vec![2, 4, 0, 0, 0, b'X'];
    t.extend(end());
    assert_eq!(walk(&t), Some(Error::Unterminated { at: 0 }));
}

#[test]
fn string_indices_past_the_set_are_refused() {
    let mut t = structure(2, 2, &[1, 2, 3, 9, 0], &["Acme", "Board", "1.0"]);
    t.extend(end());
    let bytes = t;
    let table = Table::new(&entry(bytes.len() as u32), &bytes).unwrap();
    let s = table.structures().next().unwrap().unwrap();
    assert_eq!(s.string_count(), 3);
    assert!(s.string(3).unwrap().is("1.0"));
    assert_eq!(
        s.string(4),
        Err(Error::BadStringIndex { kind: 2, index: 4 })
    );
    assert_eq!(
        Baseboard::parse(&s),
        Err(Error::BadStringIndex { kind: 2, index: 9 })
    );
    // A structure with no strings names one.
    let mut t = structure(0, 0, &[1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], &[]);
    t.extend(end());
    let table = Table::new(&entry(t.len() as u32), &t).unwrap();
    let s = table.structures().next().unwrap().unwrap();
    assert_eq!(
        Bios::parse(&s),
        Err(Error::BadStringIndex { kind: 0, index: 1 })
    );
}

#[test]
fn too_many_strings_are_refused() {
    let names: Vec<String> = (0..=MAX_STRINGS).map(|n| format!("s{n}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut t = structure(11, 1, &[1], &names);
    t.extend(end());
    assert_eq!(walk(&t), Some(Error::TooManyStrings { at: 0 }));
    let mut t = structure(11, 1, &[1], &names[..MAX_STRINGS]);
    t.extend(end());
    assert_eq!(walk(&t), None, "{MAX_STRINGS} strings are fine");
}

#[test]
fn a_3_0_table_without_type_127_is_refused_and_a_2_1_one_ends_at_its_count_or_length() {
    let mut t = board();
    t.truncate(t.len() - end().len());
    assert_eq!(walk(&t), Some(Error::MissingEnd));
    // 2.1: by its length, with no end.
    let by_length = entry_point(&entry21(2, 8, t.len() as u16, 50, 0xF_0000)).unwrap();
    let table = Table::new(&by_length, &t).unwrap();
    assert_eq!(table.structures().count(), 8);
    assert!(table.structures().all(|s| s.is_ok()));
    // 2.1: by its count, before the end.
    let t = board();
    let by_count = entry_point(&entry21(2, 8, t.len() as u16, 4, 0xF_0000)).unwrap();
    let table = Table::new(&by_count, &t).unwrap();
    assert_eq!(table.structures().count(), 4);
    assert!(table.structures().all(|s| s.is_ok()));
    let none = entry_point(&entry21(2, 8, t.len() as u16, 0, 0xF_0000)).unwrap();
    assert_eq!(Table::new(&none, &t).unwrap().structures().next(), None);
}

#[test]
fn the_structure_cap_counts_type_127() {
    let one = structure(0x80, 0, &[], &[]);
    let table_of = |n: usize, with_end: bool| {
        let mut t: Vec<u8> = one.iter().copied().cycle().take(one.len() * n).collect();
        if with_end {
            t.extend(end());
        }
        t
    };
    // MAX_STRUCTURES - 1 and the end: the most a table may hold.
    let t = table_of(MAX_STRUCTURES - 1, true);
    assert_eq!(walk(&t), None);
    // MAX_STRUCTURES and the end: one too many.
    let t = table_of(MAX_STRUCTURES, true);
    let table = Table::new(&entry(t.len() as u32), &t).unwrap();
    let ok = table.structures().filter(Result::is_ok).count();
    assert_eq!(ok, MAX_STRUCTURES);
    assert_eq!(
        table.structures().last(),
        Some(Err(Error::TooManyStructures))
    );
    // A 2.1 count past the cap is capped too.
    let t = table_of(MAX_STRUCTURES + 10, false);
    let two = Entry {
        format: Format::V21 { count: u16::MAX },
        major: 2,
        minor: 8,
        address: 0,
        length: t.len() as u32,
    };
    let table = Table::new(&two, &t).unwrap();
    assert_eq!(
        table.structures().last(),
        Some(Err(Error::TooManyStructures))
    );
}

#[test]
fn structures_claiming_the_most_they_can_are_walked_to_the_end() {
    let big = structure(0x81, 0, &[0xAB; 251], &["x"]);
    assert_eq!(big[1], 0xFF);
    let mut t = Vec::new();
    for _ in 0..200 {
        t.extend(&big);
    }
    t.extend(end());
    assert_eq!(walk(&t), None);
    let table = Table::new(&entry(t.len() as u32), &t).unwrap();
    assert_eq!(table.structures().count(), 200);
}

#[test]
fn typed_views_refuse_short_structures_and_other_types() {
    let mut t = structure(4, 4, &[1, 0, 0, 2], &["AM5", "AMD"]);
    t.extend(structure(17, 5, &[0; 8], &[]));
    t.extend(end());
    let table = Table::new(&entry(t.len() as u32), &t).unwrap();
    let all: Vec<_> = table.structures().map(Result::unwrap).collect();
    assert_eq!(
        Processor::parse(&all[0]),
        Err(Error::ShortStructure { kind: 4, length: 8 })
    );
    assert_eq!(
        MemoryDevice::parse(&all[1]),
        Err(Error::ShortStructure {
            kind: 17,
            length: 12
        })
    );
    assert_eq!(
        Bios::parse(&all[1]),
        Err(Error::WrongType { want: 0, kind: 17 })
    );
}

#[test]
fn every_cut_and_byte_flip_of_a_board_s_table_ends_in_order() {
    // Each prefix, and each byte set to 0x00 and 0xFF in turn, walked and
    // every view parsed: never a panic, and every walk ends.
    let bytes = board();
    let mut walked = 0;
    let check = |t: &[u8]| {
        let table = Table::new(&entry(t.len() as u32), t).unwrap();
        let mut steps = 0;
        for item in table.structures() {
            steps += 1;
            assert!(steps <= t.len() / 6 + 1, "the walk moves forward");
            let Ok(s) = item else { break };
            let _ = Bios::parse(&s).map(|b| b.vendor.to_string());
            let _ = Processor::parse(&s);
            let _ = MemoryDevice::parse(&s);
            let _ = smbios::types::Slot::parse(&s);
            let _ = smbios::types::OnboardDevice::parse(&s);
            let _ = smbios::types::System::parse(&s);
            let _ = Baseboard::parse(&s).map(|b| b.product.to_string());
        }
    };
    for cut in 0..=bytes.len() {
        check(&bytes[..cut]);
        walked += 1;
    }
    for at in 0..bytes.len() {
        for value in [0x00, 0xFF, 0x7F] {
            let mut t = bytes.clone();
            t[at] = value;
            check(&t);
            walked += 1;
        }
    }
    assert_eq!(walked, bytes.len() * 4 + 1);
}

#[test]
fn every_error_has_a_text() {
    let errors = [
        Error::BadAnchor,
        Error::BadChecksum,
        Error::MissingEnd,
        Error::TooManyStructures,
        Error::Unterminated { at: 0 },
        Error::WrongType { want: 0, kind: 1 },
    ];
    assert!(errors.iter().all(|e| !e.text().is_empty()));
}
