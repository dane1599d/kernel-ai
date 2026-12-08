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
fn a_2_1_entry_point_with_a_3_0_table_is_refused() {
    assert_eq!(
        entry_point(&entry21(3, 0, 100, 3, 0x1000)),
        Err(Error::VersionMismatch { major: 3, minor: 0 })
    );
    assert_eq!(
        entry_point(&entry3(2, 8, 100, 0x1000)),
        Err(Error::VersionMismatch { major: 2, minor: 8 })
    );
}

#[test]
fn a_table_past_the_mapped_area_or_the_limit_is_refused() {
    let bytes = board();
    let too_long = entry(bytes.len() as u32 + 1);
    assert_eq!(
        Table::new(&too_long, &bytes).err(),
        Some(Error::PastMapped {
            length: bytes.len() as u64 + 1,
            mapped: bytes.len()
        })
    );
    // A 3.0 maximum of 4 GiB is no reason to walk 4 GiB.
    let huge = entry(u32::MAX);
    assert_eq!(
        Table::new(&huge, &bytes).err(),
        Some(Error::TableTooBig(u64::from(u32::MAX)))
    );
    let at_limit = entry(MAX_TABLE as u32 + 1);
    assert!(matches!(
        Table::new(&at_limit, &bytes),
        Err(Error::TableTooBig(_))
    ));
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
fn a_table_without_type_127_is_refused() {
    let mut t = board();
    t.truncate(t.len() - end().len());
    assert_eq!(walk(&t), Some(Error::MissingEnd));
    // A 2.1 table whose count runs out before the end.
    let t = board();
    let short = entry_point(&entry21(2, 8, t.len() as u16, 4, 0xF_0000)).unwrap();
    let table = Table::new(&short, &t).unwrap();
    assert_eq!(
        table.structures().find_map(Result::err),
        Some(Error::MissingEnd)
    );
    assert_eq!(table.structures().filter(Result::is_ok).count(), 4);
    let none = entry_point(&entry21(2, 8, t.len() as u16, 0, 0xF_0000)).unwrap();
    assert_eq!(none.format, Format::V21 { count: 0 });
    let table = Table::new(&none, &t).unwrap();
    assert_eq!(table.structures().next(), Some(Err(Error::MissingEnd)));
}

#[test]
fn structure_and_walk_counts_are_capped() {
    // More minimal structures than the cap, with no end: refused at the cap,
    // after exactly that many.
    let one = structure(0x80, 0, &[], &[]);
    let t: Vec<u8> = one
        .iter()
        .copied()
        .cycle()
        .take(one.len() * (MAX_STRUCTURES + 10))
        .collect();
    let table = Table::new(&entry(t.len() as u32), &t).unwrap();
    let mut seen = 0;
    let mut last = None;
    for item in table.structures() {
        match item {
            Ok(_) => seen += 1,
            Err(error) => last = Some(error),
        }
    }
    assert_eq!(
        (seen, last),
        (MAX_STRUCTURES, Some(Error::TooManyStructures))
    );
    // Every structure claiming the most it can, back to back: the walk moves
    // past each and ends.
    let mut big = structure(0x81, 0, &[0xAB; 251], &["x"]);
    assert_eq!(big[1], 0xFF);
    let mut t = Vec::new();
    for _ in 0..200 {
        t.extend(&big);
    }
    t.extend(end());
    assert_eq!(walk(&t), None);
    let table = Table::new(&entry(t.len() as u32), &t).unwrap();
    assert_eq!(table.structures().count(), 200);
    big.clear();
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
