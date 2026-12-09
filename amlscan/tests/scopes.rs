//! A Scope opens an object already there, and defines nothing. The table
//! skips the terms of one whose target is missing, may fail its load at one
//! of an object that cannot hold terms, and retypes a Name it opens; and a
//! Scope of one NameSeg outside the root finds its target by the search
//! rules, maybe in a scope above. So only the terms of a Scope of the root
//! or of a predefined scope are the walk's.

#[path = "../../testkit/hostile.rs"]
mod hostile;

mod build;

use amlscan::{HEADER, How, Refused, S5, Sleep, sleep_type};
use build::*;

type Said = (How, u32, Option<Result<Sleep, Refused>>);

/// Name (\_S5_, Package (2) {a, b}).
fn s5(a: u8, b: u8) -> Vec<u8> {
    name_package(b"\\_S5_", 2, &[0x0A, a, 0x0A, b])
}

/// What \_S5_ is in a DSDT of `aml`, the first definition's values only.
fn values(aml: &[u8]) -> Said {
    let (how, definitions, first) = said(found(&dsdt(aml), S5));
    (how, definitions, first.map(|(_, values)| values))
}

#[test]
fn a_scope_of_the_root_or_a_predefined_scope_is_the_walk_s() {
    let walked = (How::Walk, 1, Some(sleep(5, 4)));
    for target in [
        &b"\\\x00"[..],
        b"\\_SB_",
        b"\\_PR_",
        b"\\_GPE",
        b"\\_TZ_",
        b"\\_SI_",
        // From the root, a NameSeg is the root's.
        b"_SB_",
        b"_GPE",
    ] {
        assert_eq!(values(&scope(target, &s5(5, 4))), walked, "{target:x?}");
    }
    // Nested, each anchored.
    let nested = scope(b"\\_SB_", &scope(b"\\_PR_", &scope(b"\\\x00", &s5(5, 4))));
    assert_eq!(values(&nested), walked);
}

#[test]
fn a_scope_of_anything_else_is_conditional() {
    let conditional = (How::Conditional, 1, Some(sleep(5, 4)));
    for (what, aml) in [
        // No \MISS: AE_NOT_FOUND, and the table skips the terms.
        ("Scope (\\MISS)", scope(b"\\MISS", &s5(5, 4))),
        // A Method cannot hold terms: ACPICA may fail the table's load.
        (
            "Method (DEV0) {} Scope (DEV0)",
            [method(b"DEV0", &[0xA4, 0x00]), scope(b"DEV0", &s5(5, 4))].concat(),
        ),
        // \_SB_.PCI0, which no table may have made.
        ("Scope (\\_SB.PCI0)", scope(b"\\\x2E_SB_PCI0", &s5(5, 4))),
        // Made by a Device, which may have been skipped as a repeat.
        (
            "Device (DEV0) {} Scope (DEV0)",
            [device(b"DEV0", &[]), scope(b"DEV0", &s5(5, 4))].concat(),
        ),
        // Inside \_SB_, _SB_ is \_SB_._SB_, or \_SB_ by the search rules.
        (
            "Scope (\\_SB) {Scope (_SB)}",
            scope(b"\\_SB_", &scope(b"_SB_", &s5(5, 4))),
        ),
        // Device (_SB_): \_SB_ is predefined, so the table skips the Device
        // and what it holds.
        ("Device (_SB_)", device(b"_SB_", &s5(5, 4))),
    ] {
        assert_eq!(values(&aml), conditional, "{what}");
    }
}

#[test]
fn a_scope_of_the_name_is_a_definition() {
    // Name (\_S5_, {5, 4}) then Scope (\_S5_) {}: ACPICA retypes the Name,
    // which then gives no values.
    let aml = [s5(5, 4), scope(b"\\_S5_", &[])].concat();
    assert_eq!(values(&aml), (How::Conditional, 2, Some(sleep(5, 4))));
    // Scope (_S5_) {} in a Device, before the Name: the search rules may
    // find \_S5_, so it is the first definition.
    let aml = [device(b"DEV0", &scope(b"_S5_", &[])), s5(5, 4)].concat();
    assert_eq!(
        said(found(&dsdt(&aml), S5)),
        (
            How::Conditional,
            2,
            Some((HEADER + 7, Err(Refused::NeedsInterpreter)))
        )
    );
}

#[test]
fn in_a_scope_the_search_rules_may_find_above_a_name_may_be_the_root_s() {
    // Device (DEV0) {} Scope (\_SB) {Scope (DEV0) {...}} Name (\_S5_, {5,
    // 5}): there is no \_SB_.DEV0, so Scope (DEV0) opens \DEV0. In it,
    // Name (^_S5_, {7, 7}) is \_S5_, and so is Name (_S5_, {7, 7}) in Scope
    // (^): the firmware's is (7, 7).
    let opened = |terms: &[u8]| {
        [
            device(b"DEV0", &[]),
            scope(b"\\_SB_", &scope(b"DEV0", terms)),
            s5(5, 5),
        ]
        .concat()
    };
    let caret = name_package(b"^_S5_", 2, &[0x0A, 0x07, 0x0A, 0x07]);
    let root = scope(
        b"^\x00",
        &name_package(b"_S5_", 2, &[0x0A, 0x07, 0x0A, 0x07]),
    );
    for terms in [caret, root] {
        assert_eq!(
            values(&opened(&terms)),
            (How::Conditional, 2, Some(sleep(7, 7))),
            "{terms:x?}"
        );
    }
    // A Field in Scope (^) there lists a unit of the root: Field (REG0)
    // {_S5_, 8}.
    let mut field = vec![0x5B, 0x81];
    field.extend(pkg(b"REG0\x01_S5_\x08"));
    assert_eq!(
        values(&opened(&scope(b"^\x00", &field))),
        (How::Conditional, 2, Some(Err(Refused::NeedsInterpreter)))
    );
    // A name anchored there is what it says: \_SB_.DEV0._S5_ is not the
    // root's.
    let anchored = name_package(b"\\\x2F\x03_SB_DEV0_S5_", 2, &[0x0A, 0x07, 0x0A, 0x07]);
    assert_eq!(
        values(&opened(&anchored)),
        (How::Walk, 1, Some(sleep(5, 5)))
    );
    // From the root, the search finds the root's DEV0 alone: Name (_S5_,
    // {7, 7}) in Scope (DEV0) there is \DEV0._S5_.
    let own = name_package(b"_S5_", 2, &[0x0A, 0x07, 0x0A, 0x07]);
    let aml = [device(b"DEV0", &[]), scope(b"DEV0", &own), s5(5, 4)].concat();
    assert_eq!(values(&aml), (How::Walk, 1, Some(sleep(5, 4))));
}

#[test]
fn an_abort_before_the_definition_is_outside_the_walk_s_answer() {
    // Method (MTHA) {} Scope (MTHA) {} Name (\_S5_, {5, 4}): ACPICA fails
    // the Scope (AE_AML_OPERAND_TYPE) and may drop the table, and then an
    // SSDT's Name (\_S5_, {7, 7}) is the firmware's. Real DSDTs open Scope
    // (\_SB.PCI0) before \_S5_, so the walk does not make each such Scope
    // conditional: How::Walk does not cover AML anywhere in the table that
    // ends its load, and the walk's answer stays (5, 4).
    let aml = [method(b"MTHA", &[]), scope(b"MTHA", &[]), s5(5, 4)].concat();
    assert_eq!(values(&aml), (How::Walk, 1, Some(sleep(5, 4))));
    let later = table(b"SSDT", &s5(7, 7));
    assert_eq!(
        sleep_type(&[&dsdt(&aml), &later], S5),
        Some((Sleep { typ_a: 5, typ_b: 4 }, How::Walk))
    );
}

#[test]
fn a_field_list_the_walk_cannot_read_is_unseen_where_a_unit_may_be_the_root_s() {
    // Field (REG0) {an element 0x04, DEV0, 8}: in the root, or in a Scope
    // the search rules may find above (Scope (\_SB) {Scope (DEV0)}), what
    // it defines is not known, so \_S5_ after it is conditional. In a
    // Device or in Scope (\_SB), no unit is the root's: the walk answers.
    let mut field = vec![0x5B, 0x81];
    field.extend(pkg(b"REG0\x00\x04DEV0\x08"));
    let conditional = (How::Conditional, 1, Some(sleep(5, 4)));
    assert_eq!(values(&[field.clone(), s5(5, 4)].concat()), conditional);
    let loose = scope(b"\\_SB_", &scope(b"DEV0", &field));
    assert_eq!(values(&[loose, s5(5, 4)].concat()), conditional);
    for aml in [device(b"DEV0", &field), scope(b"\\_SB_", &field)] {
        assert_eq!(
            values(&[aml, s5(5, 4)].concat()),
            (How::Walk, 1, Some(sleep(5, 4)))
        );
    }
}
