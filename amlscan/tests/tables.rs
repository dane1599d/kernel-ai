//! Across tables: the DSDT, then each SSDT in order, load into one
//! namespace, where the first object of a name stays and a later Name of it
//! fails.

#[path = "../../testkit/hostile.rs"]
mod hostile;

mod build;

use amlscan::{How, S5, Sleep, sleep_type};
use build::*;
use hostile::peak_alloc;

fn ssdt(aml: &[u8]) -> Vec<u8> {
    table(b"SSDT", aml)
}

/// sleep_type() of \_S5_ over `tables`, checked to allocate nothing on this
/// thread.
fn across(tables: &[&[u8]]) -> Option<(Sleep, How)> {
    let (said, peak) = peak_alloc(|| sleep_type(tables, S5));
    assert_eq!(peak, 0, "sleep_type allocated");
    said
}

fn answer(a: u8, b: u8, how: How) -> Option<(Sleep, How)> {
    Some((Sleep { typ_a: a, typ_b: b }, how))
}

#[test]
fn the_first_table_that_defines_it_answers_even_without_values() {
    // Each DSDT defines \_S5_ first, so the SSDT's Name (_S5_, {7, 7})
    // fails and the firmware has no values from it.
    let later = ssdt(&name_package(b"_S5_", 2, &[0x0A, 0x07, 0x0A, 0x07]));
    for (what, first) in [
        (
            "Name (_S5_, {8, 0}), past 7",
            name_package(b"_S5_", 2, &[0x0A, 0x08, 0x00]),
        ),
        ("Mutex (_S5_, 0)", op(&[0x5B, 0x01], b"_S5_", &[0x00])),
        ("Method (_S5_)", method(b"_S5_", &[0xA4, 0x00])),
        (
            "Device (DEV0) {Event (\\_S5_)}",
            device(b"DEV0", &op(&[0x5B, 0x02], b"\\_S5_", &[])),
        ),
    ] {
        assert_eq!(across(&[&dsdt(&first), &later]), None, "{what}");
    }
    // And with values, the first table's, whatever a later one says.
    let first = dsdt(&name_package(b"_S5_", 2, &[0x0A, 0x05, 0x00]));
    assert_eq!(across(&[&first, &later]), answer(5, 0, How::Walk));
}

#[test]
fn a_later_table_s_values_are_conditional_once_one_before_was_not_walked_whole() {
    let later = ssdt(&name_package(b"_S5_", 2, &[0x0A, 0x07, 0x0A, 0x07]));
    // The walk stops at Store (One, Local0) before the DSDT's Method
    // (_S5_), and the scan finds no Name: the DSDT may define it.
    let stops = stopped(&method(b"_S5_", &[0xA4, 0x00]));
    assert_eq!(across(&[&stops, &later]), answer(7, 7, How::Conditional));
    // An If the walk cannot follow: If (\_OSI ("Linux")) {Method (_S5_)}.
    let predicate = b"\\_OSI\x0DLinux\x00";
    let unseen = dsdt(&branch(0xA0, predicate, &method(b"_S5_", &[0xA4, 0x00])));
    assert_eq!(across(&[&unseen, &later]), answer(7, 7, How::Conditional));
    // A board's DSDT, walked whole, has no \_S5_: the SSDT's is the walk's,
    // and so after a table that is not AML.
    let none = board(&[]);
    assert_eq!(across(&[&none, &later]), answer(7, 7, How::Walk));
    assert_eq!(across(&[b"FACP", &none, &later]), answer(7, 7, How::Walk));
    // The scan's values stay the scan's.
    let scanned = stopped(&name_package(b"\\_S5_", 2, &[0x0A, 0x05, 0x00]));
    assert_eq!(across(&[&stops, &scanned]), answer(5, 0, How::Scan));
}

#[test]
fn a_device_a_later_table_repeats_holds_nothing_the_firmware_takes() {
    // Device (DEV0) {} in the DSDT, Device (DEV0) {Name (\_S5_, {5, 4})} in
    // the SSDT: the SSDT's Device is skipped with what it holds.
    let first = dsdt(&device(b"DEV0", &[]));
    let second = ssdt(&device(
        b"DEV0",
        &name_package(b"\\_S5_", 2, &[0x0A, 0x05, 0x0A, 0x04]),
    ));
    assert_eq!(across(&[&first, &second]), answer(5, 4, How::Conditional));
}
