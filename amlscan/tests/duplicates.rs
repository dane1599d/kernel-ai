//! A name defined twice: the table skips the second object and all it
//! holds, which the walk does not, so what it finds then is conditional.

#[path = "../../testkit/hostile.rs"]
mod hostile;

mod build;

use amlscan::{How, ROOT_NAMES, Refused, S5, Sleep};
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
    // With nothing found, the walk cannot say there is none.
    let aml = [device(b"DEV0", &[]), device(b"DEV0", &[])].concat();
    assert_eq!(values(&aml), (How::Scan, 0, None));
    // Device (DEV0) {} Device (DEV1) {...}: no repeat. Nor is a Device in
    // a Device of its name, \DEV0.DEV0.
    let aml = [device(b"DEV0", &[]), device(b"DEV1", &s5())].concat();
    assert_eq!(values(&aml), walked());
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
        let aml = [ahead, device(b"DEV2", &s5())].concat();
        assert_eq!(values(&aml), walked(), "{what}, then DEV2");
    }
}

#[test]
fn the_name_after_another_object_of_its_name_is_conditional() {
    // A field unit, a Mutex, an Alias or a Device named _S5_, then Name
    // (_S5_, {5, 4}): the Name fails, and \_S5_ is the other object.
    for (what, ahead) in [
        ("Field", [region(), field(b"_S5_\x08")].concat()),
        ("Mutex", op(&[0x5B, 0x01], b"_S5_", &[0x00])),
        ("Alias (\\_SB_, _S5_)", op(&[0x06], b"\\_SB__S5_", &[])),
        ("Device", device(b"_S5_", &[])),
    ] {
        assert_eq!(values(&[ahead, s5()].concat()), conditional(), "{what}");
    }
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
        let aml = [ahead, device(b"DEV2", &s5())].concat();
        assert_eq!(values(&aml), walked(), "{what}, then DEV2");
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
    // A Device in the root, and a Scope, are the walk's: a Scope defines
    // nothing, so one reopened is no repeat.
    for aml in [
        device(b"DEV0", &s5()),
        scope(b"\\_SB_", &s5()),
        scope(b"\\\x00", &s5()),
        [scope(b"\\_SB_", &[]), scope(b"\\_SB_", &s5())].concat(),
    ] {
        assert_eq!(values(&aml), walked(), "{aml:x?}");
    }
}

#[test]
fn past_root_names_the_walk_cannot_tell_a_repeat() {
    // ROOT_NAMES names in the root, \_S5_ the last: the walk's. One more,
    // before or after \_S5_, is past what it keeps.
    let names = |n: usize| -> Vec<u8> {
        (0..n)
            .flat_map(|i| name(format!("N{i:03}").as_bytes(), &[0x01]))
            .collect()
    };
    assert_eq!(values(&[names(ROOT_NAMES - 1), s5()].concat()), walked());
    assert_eq!(values(&[names(ROOT_NAMES), s5()].concat()), conditional());
    assert_eq!(values(&[s5(), names(ROOT_NAMES)].concat()), conditional());
}
