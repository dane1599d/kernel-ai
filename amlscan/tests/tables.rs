//! Across tables: the DSDT, then each SSDT in order, load into one
//! namespace, where the first object of a name stays and a later Name of it
//! fails.

#[path = "../../testkit/hostile.rs"]
mod hostile;

mod build;

use amlscan::{Error, HEADER, How, Refused, S5, Sleep, find, sleep_answer, sleep_type};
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

/// sleep_answer() of \_S5_ over `tables`, checked to allocate nothing on
/// this thread, and to give the values sleep_type() gives.
fn answer_of(tables: &[&[u8]]) -> (Option<Result<Sleep, Refused>>, How) {
    let (said, peak) = peak_alloc(|| sleep_answer(tables, S5));
    assert_eq!(peak, 0, "sleep_answer allocated");
    let values = match said {
        (Some(Ok(sleep)), how) => Some((sleep, how)),
        _ => None,
    };
    assert_eq!(across(tables), values);
    said
}

fn refused(refusal: Refused, how: How) -> (Option<Result<Sleep, Refused>>, How) {
    (Some(Err(refusal)), how)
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

#[test]
fn sleep_answer_gives_a_refusal_and_an_absence_their_how() {
    let too_big = name_package(b"\\_S5_", 2, &[0x0A, 0x08, 0x00]);
    let a_method = method(b"_S5_", &[0xA4, 0x00]);
    // The walk's refusals, where sleep_type() says only None: the
    // firmware's \_S5_ is a method, or a package with a sleep type past 7.
    assert_eq!(
        answer_of(&[&dsdt(&a_method)]),
        refused(Refused::NeedsInterpreter, How::Walk)
    );
    assert_eq!(
        answer_of(&[&dsdt(&too_big)]),
        refused(Refused::TooBig(8), How::Walk)
    );
    // Under If (OSFL), the refusal may not be the firmware's; past a stop,
    // it is the scan's; and in an SSDT after a DSDT not walked whole, the
    // DSDT may define the name where the walk did not see.
    let under = dsdt(&branch(0xA0, b"OSFL", &too_big));
    assert_eq!(
        answer_of(&[&under]),
        refused(Refused::TooBig(8), How::Conditional)
    );
    assert_eq!(
        answer_of(&[&stopped(&too_big)]),
        refused(Refused::TooBig(8), How::Scan)
    );
    let stops = stopped(&[]);
    assert_eq!(
        answer_of(&[&stops, &ssdt(&a_method)]),
        refused(Refused::NeedsInterpreter, How::Conditional)
    );
    // No table defines it: the walk's answer when each was walked whole (a
    // table that is not AML aside), the scan's when one was not.
    let none = board(&[]);
    assert_eq!(answer_of(&[&none, &ssdt(&[])]), (None, How::Walk));
    assert_eq!(answer_of(&[b"FACP", &none]), (None, How::Walk));
    assert_eq!(answer_of(&[]), (None, How::Walk));
    assert_eq!(answer_of(&[&none, &stops]), (None, How::Scan));
    assert_eq!(answer_of(&[&stops, &none]), (None, How::Scan));
    // Values carry their How as sleep_type() gives it, ranked: the walk's
    // in a later table become Conditional after one not walked whole, but
    // the scan's stay the scan's, the least certain.
    let later = ssdt(&name_package(b"_S5_", 2, &[0x0A, 0x07, 0x0A, 0x07]));
    assert_eq!(answer_of(&[&none, &later]), (Some(sleep(7, 7)), How::Walk));
    assert_eq!(
        answer_of(&[&stops, &later]),
        (Some(sleep(7, 7)), How::Conditional)
    );
    let scanned = stopped(&name_package(b"\\_S5_", 2, &[0x0A, 0x05, 0x00]));
    assert_eq!(
        answer_of(&[&stops, &scanned]),
        (Some(sleep(5, 0)), How::Scan)
    );
}

#[test]
fn a_table_cut_short_of_the_length_it_claims_is_not_walked_whole() {
    // A DSDT whose header claims 100 bytes more than were given: find()
    // refuses it, and it may define \_S5_ past the bytes given. So neither
    // an SSDT's values after it nor an absence is the walk's.
    let mut cut = dsdt(&name_package(b"\\_S5_", 2, &[0x0A, 0x05, 0x0A, 0x05]));
    let claimed = cut.len() + 100;
    cut[4..8].copy_from_slice(&(claimed as u32).to_le_bytes());
    assert_eq!(
        find(&cut, S5),
        Err(Error::BadLength {
            claimed: claimed as u64,
            have: cut.len()
        })
    );
    let later = ssdt(&name_package(b"_S5_", 2, &[0x0A, 0x07, 0x0A, 0x07]));
    assert_eq!(
        answer_of(&[&cut, &later]),
        (Some(sleep(7, 7)), How::Conditional)
    );
    assert_eq!(answer_of(&[&cut]), (None, How::Scan));
    assert_eq!(answer_of(&[&cut, &ssdt(&[])]), (None, How::Scan));
    // A table that is not AML is still skipped: one shorter than its
    // header, or another signature.
    let short = &cut[..HEADER - 1];
    assert_eq!(find(short, S5), Err(Error::NotAml));
    for other in [short, &b"FACP"[..]] {
        assert_eq!(answer_of(&[other, &later]), (Some(sleep(7, 7)), How::Walk));
        assert_eq!(answer_of(&[other]), (None, How::Walk));
    }
}
