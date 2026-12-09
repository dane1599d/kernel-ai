//! The fallback scan steps over what the walk steps over, so when the walk
//! stops before the first definition, the scan finds what the walk would.

#[path = "../../testkit/hostile.rs"]
mod hostile;

mod build;

use amlscan::{HEADER, How, Refused, S5};
use build::*;
use std::time::{Duration, Instant};

/// Name(_S5_, Package(2){7, 7}), as bytes inside something else.
fn fake() -> Vec<u8> {
    name_package(b"_S5_", 2, &[0x0A, 0x07, 0x0A, 0x07])
}

/// A path of 8 segments from the root, the first `_S5_`: its SegCount is
/// NameOp's byte, 0x08.
fn eight_deep() -> Vec<u8> {
    let mut path = vec![b'\\', 0x2F, 8];
    path.extend(b"_S5_");
    for _ in 0..7 {
        path.extend(b"AAAA");
    }
    path
}

/// Asserts that after `ahead`, \_S5_ is the root's (5, 0) and the only
/// definition, to the walk and, after Store (One, Local0), to the scan.
fn only_the_root_s_after(what: &str, ahead: &[u8]) {
    let mut aml = ahead.to_vec();
    aml.extend(root_s5());
    let at = HEADER + ahead.len();
    assert_eq!(
        said(found(&dsdt(&aml), S5)),
        (How::Walk, 1, Some((at, sleep(5, 0)))),
        "{what}: the walk"
    );
    assert_eq!(
        said(found(&stopped(&aml), S5)),
        (How::Scan, 1, Some((at + STORE.len(), sleep(5, 0)))),
        "{what}: the scan"
    );
}

#[test]
fn the_scan_steps_over_external_mutex_event_alias_and_operation_region() {
    let mut text = b"X".to_vec();
    text.extend(fake());
    let s5_in_sb = scope(b"\\_SB_", &name_package(b"_S5_", 2, &[0x0A, 0x06, 0x00]));
    for (what, ahead) in [
        // External (\_SB.EXT0, ProcessorObj): its ObjectType, 0x0C, is a
        // DWordConst's prefix, over the NameOp after it.
        (
            "External, ProcessorObj",
            op(&[0x15], b"\\\x2E_SB_EXT0", &[0x0C, 0x00]),
        ),
        // Mutex (MUTX, 10): its SyncLevel, 0x0A, is a ByteConst's prefix,
        // over the Scope opcode after it; the \_SB_._S5_ inside would be
        // taken for the root's.
        (
            "Mutex 10, then Scope (\\_SB)",
            [op(&[0x5B, 0x01], b"MUTX", &[0x0A]), s5_in_sb].concat(),
        ),
        // Mutex (MUTX, 11), 0x0B a WordConst's, into a method's body.
        (
            "Mutex 11, then a method",
            [
                op(&[0x5B, 0x01], b"MUTX", &[0x0B]),
                method(b"MTHD", &fake()),
            ]
            .concat(),
        ),
        // External (BFLD, BuffFieldObj): 0x0E, a QWordConst's, into the
        // bytes of a buffer or a string.
        (
            "External, BuffFieldObj, then a buffer",
            [
                op(&[0x15], b"BFLD", &[0x0E, 0x00]),
                buffer(b"BUF_", &fake()),
            ]
            .concat(),
        ),
        (
            "External, BuffFieldObj, then a string",
            [op(&[0x15], b"BFLD", &[0x0E, 0x00]), string(b"STR_", &text)].concat(),
        ),
        // OperationRegion (PRMR, PlatformRtMechanism, Zero, 0x10): its
        // space, 0x0B, over the offset would leave the length to read as a
        // Scope opcode, whose PkgLength is the NameOp after it.
        (
            "OperationRegion, PRM",
            op(&[0x5B, 0x80], b"PRMR", &[0x0B, 0x00, 0x0A, 0x10]),
        ),
        // Event and Alias of a path whose SegCount reads as NameOp.
        ("Event", op(&[0x5B, 0x02], &eight_deep(), &[])),
        ("Alias", op(&[0x06], &eight_deep(), b"\\ALIA")),
    ] {
        only_the_root_s_after(what, &ahead);
    }
}

#[test]
fn the_scan_steps_over_a_method_a_package_and_a_field_whole() {
    // A method whose body holds Name (_S5_, ...); four Noops make its
    // PkgLength 0x16, a byte the pass steps over.
    let mut code = fake();
    code.extend([0xA3; 4]);
    let method = method(b"MTHD", &code);
    // Name (PKG_, Package (8) {_S5_, Package (2) {7, 7}, One, One}): its
    // NumElements is NameOp's byte, before a reference to _S5_ and a
    // package of 7s; its PkgLength, 0x0F, is no opcode.
    let mut elements = b"_S5_".to_vec();
    elements.extend(&fake()[5..]);
    elements.extend([0x01, 0x01]);
    let package = name_package(b"PKG_", 8, &elements);
    // Field (RGN_, AnyAcc, NoLock, Preserve) {FLD1, 8, _S5_, 18}: FLD1's
    // width is NameOp's byte, before the field unit _S5_.
    let mut units = b"RGN_\x00FLD1\x08_S5_".to_vec();
    units.push(0x12);
    let mut field = vec![0x5B, 0x81];
    field.extend(pkg(&units));
    for (what, ahead) in [("Method", method), ("Package", package)] {
        only_the_root_s_after(what, &ahead);
    }
    // The field unit _S5_ is the root's first \_S5_, so the Name after it
    // repeats it: to the walk, the unit is the first definition, with no
    // values. The scan counts the Name alone.
    let mut aml = field.clone();
    aml.extend(root_s5());
    let at = HEADER + field.len();
    let unit = at - 5;
    assert_eq!(
        said(found(&dsdt(&aml), S5)),
        (
            How::Conditional,
            2,
            Some((unit, Err(Refused::NeedsInterpreter)))
        ),
        "Field: the walk"
    );
    assert_eq!(
        said(found(&stopped(&aml), S5)),
        (How::Scan, 1, Some((at + STORE.len(), sleep(5, 0)))),
        "Field: the scan"
    );
}

#[test]
fn processor_and_power_resource_fixed_bytes_are_stepped_over() {
    // Processor (CPU0, 1, 0, 10) and PowerResource (PWR0, 0, 0x0A00), each
    // holding Name (\_S5_, ...): a fixed byte of 0x0A read as an opcode
    // would take the NameOp after it as a ByteConst's byte. Each may repeat
    // one already there, so to the walk what it holds is conditional.
    for (what, object) in [
        (
            "Processor",
            kin(
                &[0x5B, 0x83],
                b"CPU0",
                &[0x01, 0, 0, 0, 0, 0x0A],
                &root_s5(),
            ),
        ),
        (
            "PowerResource",
            kin(&[0x5B, 0x84], b"PWR0", &[0x00, 0x00, 0x0A], &root_s5()),
        ),
    ] {
        let at = HEADER + object.len() - root_s5().len();
        assert_eq!(
            said(found(&dsdt(&object), S5)),
            (How::Conditional, 1, Some((at, sleep(5, 0)))),
            "{what}: the walk"
        );
        assert_eq!(
            said(found(&stopped(&object), S5)),
            (How::Scan, 1, Some((at + STORE.len(), sleep(5, 0)))),
            "{what}: the scan"
        );
    }
}

#[test]
fn a_string_is_read_to_its_nul_whatever_its_bytes() {
    // Name (STR_, "\x80" Name (_S5_, ...)), then \_S5_: a byte past 0x7F
    // does not end the string, for the walk or the scan.
    let mut text = vec![0x80];
    text.extend(fake());
    only_the_root_s_after("a byte past 0x7F", &string(b"STR_", &text));
}

#[test]
fn a_run_of_string_prefixes_is_scanned_in_linear_time() {
    // 64 KiB of StringPrefix and no NUL. The walk stops at the first; the
    // scan notes that no String starts before the end, where reading each
    // to the end would take 2^31 steps.
    let t = dsdt(&vec![0x0D; 1 << 16]);
    let start = Instant::now();
    assert_eq!(said(found(&t, S5)), (How::Scan, 0, None));
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "{:?}",
        start.elapsed()
    );
}
