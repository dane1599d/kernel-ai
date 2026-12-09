//! CreateField and its kin at the namespace level: a ThinkPad's DSDT makes
//! the fields of PCI0's _CRS at the Device's level, which the walk steps
//! over by their operands, and a buffer field of the name is a definition.
//! An operand the walk cannot step over still stops it.

#[path = "../../testkit/hostile.rs"]
mod hostile;

mod build;

use amlscan::{HEADER, How, Refused, S5, Sleep, sleep_type};
use build::*;

type Said = (How, u32, Option<Result<Sleep, Refused>>);

/// Name (\_S5_, Package (2) {5, 4}).
fn s5() -> Vec<u8> {
    name_package(b"\\_S5_", 2, &[0x0A, 0x05, 0x0A, 0x04])
}

/// What \_S5_ is in a DSDT of `aml`, the first definition's values only.
fn values(aml: &[u8]) -> Said {
    let (how, definitions, first) = said(found(&dsdt(aml), S5));
    (how, definitions, first.map(|(_, values)| values))
}

fn walked() -> Said {
    (How::Walk, 1, Some(sleep(5, 4)))
}

fn scanned() -> Said {
    (How::Scan, 1, Some(sleep(5, 4)))
}

/// Name (_CRS, Buffer (0x40) {...}), PCI0's resource template.
fn crs() -> Vec<u8> {
    buffer(b"_CRS", &[0x88; 0x40])
}

/// `op`, then its operands, then the NameString of the field it makes.
fn create(op: &[u8], operands: &[&[u8]], field: &[u8]) -> Vec<u8> {
    let mut out = op.to_vec();
    for operand in operands {
        out.extend(*operand);
    }
    out.extend(field);
    out
}

/// Each of the six, of `source` at constant indices as iASL encodes a
/// resource tag (\_SB.PCI0._Y00._LEN, say): CreateDWordField (`source`,
/// 0x10, `field`) and its kin, CreateField with a bit count too.
fn each(source: &[u8], field: &[u8]) -> [(&'static str, Vec<u8>); 6] {
    [
        (
            "CreateDWordField",
            create(&[0x8A], &[source, &[0x0A, 0x10]], field),
        ),
        (
            "CreateWordField",
            create(&[0x8B], &[source, &[0x0A, 0x14]], field),
        ),
        (
            "CreateByteField",
            create(&[0x8C], &[source, &[0x0A, 0x16]], field),
        ),
        (
            "CreateBitField",
            create(&[0x8D], &[source, &[0x0B, 0x78, 0x01]], field),
        ),
        (
            "CreateQWordField",
            create(&[0x8F], &[source, &[0x0A, 0x20]], field),
        ),
        (
            "CreateField",
            create(
                &[0x5B, 0x13],
                &[source, &[0x0B, 0x40, 0x01], &[0x0A, 0x10]],
                field,
            ),
        ),
    ]
}

/// A ThinkPad-shaped DSDT: Scope (\_SB) {Device (PCI0) {Name (_HID) ...
/// Name (_CRS, ResourceTemplate) CreateDWordField (_CRS, ..., C0LN) and
/// its kin, Method (_OSC) {CreateDWordField (Arg3, 0, CDW1) ...}, Device
/// (LPCB) {...}}}, then `tail`.
fn thinkpad(tail: &[u8]) -> Vec<u8> {
    let mut pci0 = name(b"_HID", &[0x0C, 0x41, 0xD0, 0x0A, 0x08]);
    pci0.extend(name(b"_CID", &[0x0C, 0x41, 0xD0, 0x0A, 0x03]));
    pci0.extend(name(b"_UID", &[0x00]));
    pci0.extend(name(b"_S3D", &[0x0A, 0x02]));
    pci0.extend(crs());
    for (i, (_, field)) in each(b"_CRS", b"C0LN").into_iter().enumerate() {
        // C0LN, C1LN, ...: each a field of its own.
        let mut field = field;
        let at = field.len() - 3;
        field[at] = b'0' + i as u8;
        pci0.extend(field);
    }
    pci0.extend(create(
        &[0x8A],
        &[b"\\/\x03_SB_PCI0_CRS", &[0x0A, 0x1C]],
        b"M1MN",
    ));
    let mut osc = vec![0x8A, 0x6B, 0x00];
    osc.extend(b"CDW1");
    osc.extend([0xA4, 0x6B]);
    pci0.extend(method(b"_OSC", &osc));
    pci0.extend(device(b"LPCB", &name(b"_ADR", &[0x0C, 0, 0, 0x1F, 0])));
    let mut aml = scope(b"\\_SB_", &device(b"PCI0", &pci0));
    aml.extend(tail);
    aml
}

#[test]
fn a_thinkpad_s_dsdt_with_fields_at_pci0_s_level_is_walked() {
    // \_S5_ after PCI0, as ThinkPads lay it out, and before it.
    let s5_7 = name_package(b"\\_S5_", 4, &[0x0A, 0x07, 0x00, 0x00, 0x00]);
    let after = dsdt(&thinkpad(&s5_7));
    let mut before = s5_7.clone();
    before.extend(thinkpad(&name(b"_S4_", &[0x01])));
    for table in [after, dsdt(&before)] {
        let (how, definitions, first) = said(found(&table, S5));
        assert_eq!((how, definitions), (How::Walk, 1));
        assert_eq!(first.map(|(_, values)| values), Some(sleep(7, 0)));
        assert_eq!(
            sleep_type(&[&table], S5),
            Some((Sleep { typ_a: 7, typ_b: 0 }, How::Walk))
        );
    }
    // And in Scope (\_SB.PCI0) of a later part of the table.
    let later = scope(b"\\._SB_PCI0", &each(b"_CRS", b"C9LN")[0].1);
    assert_eq!(values(&thinkpad(&[later, s5()].concat())), walked());
}

#[test]
fn each_of_the_six_is_stepped_over_by_its_operands() {
    // In the root, in a Device and in Scope (\_SB): each field is the
    // walk's to step over, and \_S5_ after it the walk's answer. A count of
    // operands one off would read the next term as the NameString and stop.
    for (what, field) in each(b"_CRS", b"FLD0") {
        let ahead = [crs(), field].concat();
        assert_eq!(values(&[ahead.clone(), s5()].concat()), walked(), "{what}");
        let ahead = device(b"DEV0", &ahead);
        assert_eq!(values(&[ahead.clone(), s5()].concat()), walked(), "{what}");
        let ahead = scope(b"\\_SB_", &ahead);
        assert_eq!(values(&[ahead, s5()].concat()), walked(), "{what}");
    }
    // Each form of operand the walk steps over, in a Device: a name of each
    // encoding, a Buffer, a String, and each integer encoding. The walk
    // reads none of their values, so Ones past the buffer's end is stepped
    // over as any index is.
    let sources: [&[u8]; 6] = [
        b"\\._SB_PCI0",
        b"^_CRS",
        b"\\/\x03_SB_PCI0_CRS",
        &[0x11, 0x05, 0x0A, 0x02, 0x00, 0x00],
        b"\x0Dabcd\x00",
        &[0x0C, 0x01, 0x02, 0x03, 0x04],
    ];
    let indices: [&[u8]; 7] = [
        &[0x00],
        &[0x01],
        &[0xFF],
        &[0x0A, 0x08],
        &[0x0B, 0x10, 0x00],
        &[0x0C, 0x20, 0, 0, 0],
        &[0x0E, 0x40, 0, 0, 0, 0, 0, 0, 0],
    ];
    for source in sources {
        for index in indices {
            let field = create(&[0x8A], &[source, index], b"FLD0");
            let aml = [device(b"DEV0", &field), s5()].concat();
            assert_eq!(values(&aml), walked(), "{source:x?} {index:x?}");
            let field = create(&[0x5B, 0x13], &[source, index, index], b"FLD0");
            let aml = [device(b"DEV0", &field), s5()].concat();
            assert_eq!(values(&aml), walked(), "{source:x?} {index:x?}");
        }
    }
}

#[test]
fn an_operand_the_walk_cannot_step_over_still_stops_it() {
    // CreateDWordField (_CRS, 0x10, FLD0) is the walk's, but with the index
    // Add (0x10, 4) or Local0, or the source Arg0 or DerefOf (BUF0), the
    // walk stops at it, and the scan finds \_S5_ after it.
    let stepped = create(&[0x8A], &[b"_CRS", &[0x0A, 0x10]], b"FLD0");
    assert_eq!(values(&[stepped, s5()].concat()), walked());
    for (what, field) in [
        (
            "Add",
            create(
                &[0x8A],
                &[b"_CRS", &[0x72, 0x0A, 0x10, 0x0A, 0x04, 0x00]],
                b"FLD0",
            ),
        ),
        ("Local0", create(&[0x8A], &[b"_CRS", &[0x60]], b"FLD0")),
        ("Arg0", create(&[0x8D], &[&[0x68], &[0x00]], b"FLD0")),
        ("DerefOf", create(&[0x8C], &[b"\x83BUF0", &[0x00]], b"FLD0")),
        (
            "a bit count of Local0",
            create(&[0x5B, 0x13], &[b"_CRS", &[0x00], &[0x60]], b"FLD0"),
        ),
        // No NameString: the next term's NameOp.
        ("no name", create(&[0x8F], &[b"_CRS", &[0x00]], b"")),
    ] {
        assert_eq!(values(&[field, s5()].concat()), scanned(), "{what}");
    }
    // A field whose NameString runs past its Device stops the walk too.
    let field = create(&[0x8A], &[b"_CRS", &[0x00]], b"FL");
    let aml = [device(b"DEV0", &field), b"D0".to_vec(), s5()].concat();
    assert_eq!(values(&aml), scanned());
}

#[test]
fn a_buffer_field_of_the_name_is_a_definition() {
    // CreateDWordField (BUF0, 0, _S5_) in the root makes \_S5_ a buffer
    // field, and the Name after it fails: two definitions, the first
    // giving no values. After the Name, it is the one that fails.
    for (what, field) in each(b"BUF0", b"_S5_") {
        let aml = [buffer(b"BUF0", &[0; 8]), field.clone(), s5()].concat();
        let at = HEADER + buffer(b"BUF0", &[0; 8]).len();
        assert_eq!(
            said(found(&dsdt(&aml), S5)),
            (
                How::Conditional,
                2,
                Some((at, Err(Refused::NeedsInterpreter)))
            ),
            "{what}"
        );
        let aml = [s5(), field.clone()].concat();
        assert_eq!(
            values(&aml),
            (How::Conditional, 2, Some(sleep(5, 4))),
            "{what}"
        );
        // A Device's own _S5_ is not the root's; \_S5_ from it is.
        let own = device(b"DEV0", &field);
        assert_eq!(values(&[own, s5()].concat()), walked(), "{what}");
    }
    let anchored = device(b"DEV0", &create(&[0x8A], &[b"BUF0", &[0x00]], b"\\_S5_"));
    assert_eq!(
        values(&[anchored, s5()].concat()),
        (How::Conditional, 2, Some(Err(Refused::NeedsInterpreter)))
    );
}

#[test]
fn a_hundred_thousand_fields_are_walked_in_linear_time() {
    let mut aml = crs();
    for i in 0..100_000u32 {
        let name = [
            b'F',
            b'A' + (i / 676 % 26) as u8,
            b'A' + (i / 26 % 26) as u8,
            b'A' + (i % 26) as u8,
        ];
        aml.extend(create(&[0x8A], &[b"_CRS", &[0x0A, 0x10]], &name));
    }
    aml.extend(s5());
    let start = std::time::Instant::now();
    assert_eq!(values(&aml), walked());
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
}
