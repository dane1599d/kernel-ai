//! A name defined twice: the table skips the second object and all it
//! holds, which the walk does not. Any object of the name the root defines
//! is a definition, and what a Device or its kin holds is conditional, so
//! no other repeat can change the answer.

#[path = "../../testkit/hostile.rs"]
mod hostile;

mod build;

use amlscan::{HEADER, How, Refused, S5, Sleep};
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

fn conditional() -> Said {
    (How::Conditional, 1, Some(sleep(5, 4)))
}

/// Another object of the name first, then the Name: two definitions, and
/// the first gives no values.
fn other_first() -> Said {
    (How::Conditional, 2, Some(Err(Refused::NeedsInterpreter)))
}

/// OperationRegion (REG0, SystemIO, 0x80, 0x10).
fn region() -> Vec<u8> {
    op(&[0x5B, 0x80], b"REG0", &[0x01, 0x0A, 0x80, 0x0A, 0x10])
}

/// Field (REG0, AnyAcc, NoLock, Preserve) {`list`}.
fn field(list: &[u8]) -> Vec<u8> {
    let mut body = b"REG0\x00".to_vec();
    body.extend(list);
    let mut out = vec![0x5B, 0x81];
    out.extend(pkg(&body));
    out
}

/// Processor (`name`, 1, 0, 0) {`terms`}.
fn processor(name: &[u8], terms: &[u8]) -> Vec<u8> {
    kin(&[0x5B, 0x83], name, &[0x01, 0, 0, 0, 0, 0], terms)
}

#[test]
fn a_device_the_root_defines_twice_is_conditional() {
    // Device (DEV0) {} Device (DEV0) {Name (\_S5_, {5, 4})}: the firmware
    // skips the second Device, so has no \_S5_.
    let aml = [device(b"DEV0", &[]), device(b"DEV0", &s5())].concat();
    assert_eq!(values(&aml), conditional());
    // With nothing of the name anywhere, a repeat changes nothing: there is
    // none.
    let aml = [device(b"DEV0", &[]), device(b"DEV0", &[])].concat();
    assert_eq!(values(&aml), (How::Walk, 0, None));
    // Device (DEV0) {} Device (DEV1) {...}: no repeat, but the walk does
    // not keep names to tell, so what a Device holds is conditional. A
    // Device in a Device of its name, \DEV0.DEV0, then \_S5_ in the root.
    let aml = [device(b"DEV0", &[]), device(b"DEV1", &s5())].concat();
    assert_eq!(values(&aml), conditional());
    let aml = [device(b"DEV0", &device(b"DEV0", &[])), s5()].concat();
    assert_eq!(values(&aml), walked());
}

#[test]
fn any_object_then_a_device_of_its_name_is_conditional() {
    let named = |opcode: &[u8], tail: &[u8]| op(opcode, b"DEV0", tail);
    for (what, ahead) in [
        ("Name", name(b"DEV0", &[0x01])),
        ("Method", method(b"DEV0", &[0xA4, 0x00])),
        ("Mutex", named(&[0x5B, 0x01], &[0x00])),
        ("Event", named(&[0x5B, 0x02], &[])),
        (
            "OperationRegion",
            named(&[0x5B, 0x80], &[0x01, 0x0A, 0x80, 0x0A, 0x10]),
        ),
        ("Alias (\\_SB_, DEV0)", op(&[0x06], b"\\_SB_DEV0", &[])),
        ("Field", [region(), field(b"DEV0\x08")].concat()),
        ("Processor", processor(b"DEV0", &[])),
        (
            "PowerResource",
            kin(&[0x5B, 0x84], b"DEV0", &[0, 0, 0], &[]),
        ),
        ("ThermalZone", kin(&[0x5B, 0x85], b"DEV0", &[], &[])),
        // The root's, from Scope (\) and from a Device.
        ("Scope (\\)", scope(b"\\\x00", &name(b"DEV0", &[0x01]))),
        ("Name (^DEV0)", device(b"DEV1", &name(b"^DEV0", &[0x01]))),
    ] {
        let aml = [ahead.clone(), device(b"DEV0", &s5())].concat();
        assert_eq!(values(&aml), conditional(), "{what}");
        let aml = [ahead.clone(), device(b"DEV2", &s5())].concat();
        assert_eq!(values(&aml), conditional(), "{what}, then DEV2");
        // In the root, \_S5_ after it is the walk's.
        let aml = [ahead, s5()].concat();
        assert_eq!(values(&aml), walked(), "{what}, then \\_S5_");
    }
}

#[test]
fn the_name_after_another_object_of_its_name_is_conditional() {
    // A field unit, a Mutex, an Alias or a Device named _S5_, then Name
    // (_S5_, {5, 4}): the Name fails, and \_S5_ is the other object, which
    // is a definition with no values.
    for (what, ahead) in [
        ("Field", [region(), field(b"_S5_\x08")].concat()),
        ("Mutex", op(&[0x5B, 0x01], b"_S5_", &[0x00])),
        ("Alias (\\_SB_, _S5_)", op(&[0x06], b"\\_SB__S5_", &[])),
        ("Device", device(b"_S5_", &[])),
    ] {
        assert_eq!(values(&[ahead, s5()].concat()), other_first(), "{what}");
    }
}

#[test]
fn any_object_of_the_name_in_the_root_is_a_definition() {
    // Each alone, at the table's first byte: \_S5_ is that object.
    let refused = (How::Walk, 1, Some((HEADER, Err(Refused::NeedsInterpreter))));
    let mut index = vec![0x5B, 0x86];
    index.extend(pkg(b"IDX0DAT0\x01_S5_\x08"));
    let mut bank = vec![0x5B, 0x87];
    bank.extend(pkg(b"REG0BNK0\x0A\x01\x01_S5_\x08"));
    for (what, object) in [
        ("Mutex", op(&[0x5B, 0x01], b"_S5_", &[0x00])),
        ("Event", op(&[0x5B, 0x02], b"\\_S5_", &[])),
        (
            "OperationRegion",
            op(&[0x5B, 0x80], b"_S5_", &[0x01, 0x0A, 0x80, 0x0A, 0x10]),
        ),
        ("Method", method(b"_S5_", &[0xA4, 0x00])),
        ("Device", device(b"_S5_", &[])),
        ("Processor", processor(b"_S5_", &[])),
        (
            "PowerResource",
            kin(&[0x5B, 0x84], b"_S5_", &[0, 0, 0], &[]),
        ),
        ("ThermalZone", kin(&[0x5B, 0x85], b"_S5_", &[], &[])),
    ] {
        assert_eq!(said(found(&dsdt(&object), S5)), refused, "{what}");
    }
    // A field unit is at its own offset in the list.
    for (what, object, at) in [("IndexField", index, 12), ("BankField", bank, 14)] {
        assert_eq!(
            said(found(&dsdt(&object), S5)),
            (
                How::Walk,
                1,
                Some((HEADER + at, Err(Refused::NeedsInterpreter)))
            ),
            "{what}"
        );
    }
    // An Alias is made only if what it names is there: Alias (FLGA, _S5_)
    // with no FLGA leaves \_S5_ to a Name after it. The walk cannot tell.
    let alias = op(&[0x06], b"FLGA_S5_", &[]);
    assert_eq!(
        said(found(&dsdt(&alias), S5)),
        (
            How::Conditional,
            1,
            Some((HEADER, Err(Refused::NeedsInterpreter)))
        )
    );
    assert_eq!(values(&[alias, s5()].concat()), other_first());
    // A Device's own Mutex (_S5_) is not the root's; its Mutex (\_S5_) is,
    // in a Device the table may skip.
    let own = device(b"DEV0", &op(&[0x5B, 0x01], b"_S5_", &[0x00]));
    assert_eq!(values(&own), (How::Walk, 0, None));
    let root = device(b"DEV0", &op(&[0x5B, 0x01], b"\\_S5_", &[0x00]));
    assert_eq!(
        values(&root),
        (How::Conditional, 1, Some(Err(Refused::NeedsInterpreter)))
    );
}

#[test]
fn past_a_stop_the_other_objects_the_walk_saw_count_with_the_scan_s_names() {
    // Mutex (_S5_, 0), Store (One, Local0), Name (\_S5_, {5, 4}): the walk
    // saw the Mutex, the scan the Name past the stop. Two definitions.
    let aml = [op(&[0x5B, 0x01], b"_S5_", &[0x00]), STORE.to_vec(), s5()].concat();
    assert_eq!(
        said(found(&dsdt(&aml), S5)),
        (
            How::Conditional,
            2,
            Some((HEADER, Err(Refused::NeedsInterpreter)))
        )
    );
    // One in an If (One) the walk could not follow is dropped with it: If
    // (One) {Mutex (_S5_, 0) Store (One, Local0)}, Name (\_S5_, {5, 4}),
    // Store (One, Local0).
    let mutex = [op(&[0x5B, 0x01], b"_S5_", &[0x00]), STORE.to_vec()].concat();
    let aml = [branch(0xA0, &[0x01], &mutex), s5(), STORE.to_vec()].concat();
    assert_eq!(values(&aml), conditional());
}

#[test]
fn every_field_element_is_stepped_over_to_the_units() {
    // Field (REG0) {Offset (2), AccessAs (ByteAcc), Connection (CON0),
    // Connection (Buffer (2) {...}), AccessAs (BufferAcc, AttribBytes (4)),
    // FLD1, 0x105, DEV0, 8}, then Device (DEV0) {...}: a repeat. Then
    // Device (DEV2) {...}: none, which the walk can tell only when it reads
    // each element right.
    let mut list = vec![0x00, 0x10, 0x01, 0x01, 0x00];
    list.extend(b"\x02CON0");
    list.extend([0x02, 0x11]);
    list.extend(pkg(&[0x0A, 0x02, 0xAB, 0xCD]));
    list.extend([0x03, 0x05, 0x0B, 0x04]);
    list.extend(b"FLD1\x45\x10DEV0\x08");
    // IndexField (IDX0, DAT0, ByteAcc, NoLock, Preserve) {DEV0, 8} and
    // BankField (REG0, BNK0, 1, ByteAcc, NoLock, Preserve) {DEV0, 8}.
    let mut index = vec![0x5B, 0x86];
    index.extend(pkg(b"IDX0DAT0\x01DEV0\x08"));
    let mut bank = vec![0x5B, 0x87];
    bank.extend(pkg(b"REG0BNK0\x0A\x01\x01DEV0\x08"));
    for (what, ahead) in [
        ("Field", [region(), field(&list)].concat()),
        ("IndexField", index),
        ("BankField", bank),
    ] {
        let aml = [ahead.clone(), device(b"DEV0", &s5())].concat();
        assert_eq!(values(&aml), conditional(), "{what}");
        let aml = [ahead.clone(), device(b"DEV2", &s5())].concat();
        assert_eq!(values(&aml), conditional(), "{what}, then DEV2");
        // A list it misread would be unseen, and \_S5_ after it conditional.
        let aml = [ahead.clone(), s5()].concat();
        assert_eq!(values(&aml), walked(), "{what}, then \\_S5_");
        // With the unit DEV0 named _S5_ instead, it is the first definition.
        let unit = ahead.len() - 5;
        let mut renamed = ahead;
        renamed[unit..unit + 4].copy_from_slice(b"_S5_");
        assert_eq!(
            said(found(&dsdt(&[renamed, s5()].concat()), S5)),
            (
                How::Conditional,
                2,
                Some((HEADER + unit, Err(Refused::NeedsInterpreter)))
            ),
            "{what}, its unit _S5_"
        );
    }
    // A list the walk cannot read (an element 0x04): what it defines is
    // not known, so the rest is unseen.
    let aml = [region(), field(b"\x04DEV0\x08"), s5()].concat();
    assert_eq!(values(&aml), conditional());
    // Outside the root, a field is skipped whole.
    let aml = [scope(b"\\_SB_", &field(b"\x04DEV0\x08")), s5()].concat();
    assert_eq!(values(&aml), walked());
}

#[test]
fn a_device_outside_the_root_may_repeat_one_the_walk_did_not_see() {
    // Scope (\_SB) {Device (DEV0) {}} Scope (\_SB) {Device (DEV0) {Name
    // (\_S5_, {5, 4})}}: the second Device repeats the first, which the
    // walk keeps no name of.
    let aml = [
        scope(b"\\_SB_", &device(b"DEV0", &[])),
        scope(b"\\_SB_", &device(b"DEV0", &s5())),
    ]
    .concat();
    assert_eq!(values(&aml), conditional());
    // So any Device or its kin outside the root: a Processor in Scope
    // (\_PR), a Device in a Device.
    for aml in [
        scope(b"\\_PR_", &processor(b"CPU0", &s5())),
        device(b"DEV0", &device(b"DEV1", &s5())),
    ] {
        assert_eq!(values(&aml), conditional(), "{aml:x?}");
    }
    // A Device in the root is conditional too: it may repeat an earlier
    // table's, or a predefined one.
    assert_eq!(values(&device(b"DEV0", &s5())), conditional());
    // A Scope of the root or of \_SB_ is the walk's: a Scope defines
    // nothing, so one reopened is no repeat.
    for aml in [
        scope(b"\\_SB_", &s5()),
        scope(b"\\\x00", &s5()),
        [scope(b"\\_SB_", &[]), scope(b"\\_SB_", &s5())].concat(),
    ] {
        assert_eq!(values(&aml), walked(), "{aml:x?}");
    }
}

#[test]
fn however_many_names_the_root_defines_the_walk_answers() {
    // 63, 64 or 2000 names in the root, \_S5_ the last or the first, and
    // names defined twice: no repeat can change \_S5_, so it is the walk's.
    let names = |n: usize| -> Vec<u8> {
        (0..n)
            .flat_map(|i| name(format!("N{i:03X}").as_bytes(), &[0x01]))
            .collect()
    };
    assert_eq!(values(&[names(63), s5()].concat()), walked());
    assert_eq!(values(&[names(64), s5()].concat()), walked());
    assert_eq!(values(&[s5(), names(64)].concat()), walked());
    for aml in [
        [names(2000), s5()].concat(),
        [s5(), names(2000)].concat(),
        [names(2), names(2), s5()].concat(),
    ] {
        assert_eq!(values(&aml), walked());
    }
}

#[test]
fn a_dsdt_shaped_like_a_pc_s_is_walked() {
    // Names, OperationRegion (GNVS) and Field (GNVS) {1500 units}, 20
    // methods, Scope (\_SB) {Device (PCI0) {Name (_HID) Device (LPCB)
    // {}}}, and \_S5_ last or first, as Intel's and AMD's DSDTs lay out.
    let mut units = b"GNVS\x01".to_vec();
    for i in 0..1500 {
        units.extend(format!("U{i:03X}").as_bytes());
        units.push(0x08);
    }
    let mut body = Vec::new();
    for flag in [&b"SS1_"[..], b"SS3_", b"SS4_", b"OSYS"] {
        body.extend(name(flag, &[0x01]));
    }
    body.extend(op(
        &[0x5B, 0x80],
        b"GNVS",
        &[0x00, 0x0C, 0x00, 0xE0, 0xEB, 0xBF, 0x0B, 0x00, 0x08],
    ));
    body.extend([0x5B, 0x81]);
    body.extend(pkg(&units));
    for i in 0..20 {
        body.extend(method(format!("M{i:03}").as_bytes(), &[0xA4, 0x00]));
    }
    let hid = name(b"_HID", &[0x0C, 0x41, 0xD0, 0x0A, 0x08]);
    body.extend(scope(
        b"\\_SB_",
        &device(b"PCI0", &[hid, device(b"LPCB", &[])].concat()),
    ));
    assert_eq!(values(&[body.clone(), s5()].concat()), walked());
    assert_eq!(values(&[s5(), body].concat()), walked());
}

#[test]
fn past_a_stop_the_walk_s_count_stands_when_the_scan_counts_fewer() {
    // Name (\_S5_, {5, 5}) Device (DEV0) {} Scope (\_SB) {Scope (DEV0)
    // {Name (^_S5_, {7, 7})}} Store (One, Local0): Scope (DEV0) may find
    // \DEV0 by the search rules, so ^_S5_ may be \_S5_, a second Name. The
    // walk counts it; the scan past the stop, which keeps the depth it
    // reads, does not. So the count is the walk's two, and conditional.
    let inner = scope(
        b"DEV0",
        &name_package(b"^_S5_", 2, &[0x0A, 0x07, 0x0A, 0x07]),
    );
    let aml = [
        name_package(b"\\_S5_", 2, &[0x0A, 0x05, 0x0A, 0x05]),
        device(b"DEV0", &[]),
        scope(b"\\_SB_", &inner),
        STORE.to_vec(),
    ]
    .concat();
    assert_eq!(
        said(found(&dsdt(&aml), S5)),
        (How::Conditional, 2, Some((HEADER, sleep(5, 5))))
    );
}
