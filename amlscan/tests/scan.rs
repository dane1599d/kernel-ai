//! Tables built as firmware lays them out, \_S5_ in each place it can be,
//! and each way its bytes can be wrong.

#[path = "../../testkit/hostile.rs"]
mod hostile;

use amlscan::{Error, Found, HEADER, How, MAX_DEPTH, Refused, S3, S5, Sleep, find, sleep_type};
use hostile::{fuzz, peak_alloc, truncations};

/// `body` behind its PkgLength, whose count includes its own bytes.
fn pkg(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for follow in 0..=3usize {
        let total = body.len() + 1 + follow;
        let fits = match follow {
            0 => total < 0x40,
            n => total < 1 << (4 + 8 * n),
        };
        if !fits {
            continue;
        }
        if follow == 0 {
            out.push(total as u8);
        } else {
            out.push((follow as u8) << 6 | (total & 0xF) as u8);
            for i in 0..follow {
                out.push((total >> (4 + 8 * i)) as u8);
            }
        }
        break;
    }
    out.extend(body);
    out
}

/// Name(`name`, Package(n){elements}): `elements` already encoded.
fn name_package(name: &[u8], count: u8, elements: &[u8]) -> Vec<u8> {
    let mut out = vec![0x08];
    out.extend(name);
    out.push(0x12);
    let mut body = vec![count];
    body.extend(elements);
    out.extend(pkg(&body));
    out
}

/// Scope(name){terms}.
fn scope(name: &[u8], terms: &[u8]) -> Vec<u8> {
    let mut body = name.to_vec();
    body.extend(terms);
    let mut out = vec![0x10];
    out.extend(pkg(&body));
    out
}

/// Device(name){terms}.
fn device(name: &[u8], terms: &[u8]) -> Vec<u8> {
    let mut body = name.to_vec();
    body.extend(terms);
    let mut out = vec![0x5B, 0x82];
    out.extend(pkg(&body));
    out
}

/// Method(name, 0){body}.
fn method(name: &[u8], code: &[u8]) -> Vec<u8> {
    let mut body = name.to_vec();
    body.push(0);
    body.extend(code);
    let mut out = vec![0x14];
    out.extend(pkg(&body));
    out
}

/// If (`op` 0xA0), Else (0xA1, no predicate) or While (0xA2):
/// `op`(predicate){terms}.
fn branch(op: u8, predicate: &[u8], terms: &[u8]) -> Vec<u8> {
    let mut body = predicate.to_vec();
    body.extend(terms);
    let mut out = vec![op];
    out.extend(pkg(&body));
    out
}

/// A DSDT (or `signature`) of `aml`, its length right.
fn table(signature: &[u8; 4], aml: &[u8]) -> Vec<u8> {
    let mut t = vec![0u8; HEADER];
    t[..4].copy_from_slice(signature);
    t.extend(aml);
    let len = t.len() as u32;
    t[4..8].copy_from_slice(&len.to_le_bytes());
    t
}

fn dsdt(aml: &[u8]) -> Vec<u8> {
    table(b"DSDT", aml)
}

/// A board's DSDT: a device with an operation region, a field and a method
/// whose body names "_S5_" in a string, then \_S5_ as Package(4){5, 0, 0, 0}.
fn board(s5: &[u8]) -> Vec<u8> {
    let mut lpc = vec![0x5B, 0x80];
    lpc.extend(b"PIRQ");
    lpc.extend([0x02, 0x0A, 0x60, 0x0A, 0x04]);
    lpc.extend([0x5B, 0x81]);
    lpc.extend(pkg(&[
        b'P', b'I', b'R', b'Q', 0x01, b'P', b'R', b'Q', b'A', 0x08,
    ]));
    lpc.extend(method(
        b"_STA",
        &[
            0x70, 0x0D, b'_', b'S', b'5', b'_', 0x00, 0x60, 0xA4, 0x0A, 0x0F,
        ],
    ));
    let mut sb = device(b"LPCB", &lpc);
    sb.extend([0x08]);
    sb.extend(b"_HID");
    sb.extend([0x0C, 0x41, 0xD0, 0x0A, 0x03]);
    let mut aml = scope(b"\\_SB_", &sb);
    aml.extend(s5);
    aml.extend(name_package(b"_S4_", 4, &[0x0A, 0x04, 0x00, 0x00, 0x00]));
    dsdt(&aml)
}

fn s5_of(table: &[u8]) -> Found {
    find(table, S5).expect("a table")
}

fn sleep(a: u8, b: u8) -> Result<Sleep, Refused> {
    Ok(Sleep { typ_a: a, typ_b: b })
}

#[test]
fn a_board_s_s5_is_found_by_the_walk() {
    let t = board(&name_package(b"\\_S5_", 4, &[0x0A, 0x05, 0x00, 0x00, 0x00]));
    let found = s5_of(&t);
    assert_eq!(found.how, How::Walk);
    assert_eq!(found.definitions, 1);
    assert_eq!(found.first.unwrap().1, sleep(5, 0));
    assert_eq!(
        sleep_type(&[&t], S5),
        Some((Sleep { typ_a: 5, typ_b: 0 }, How::Walk))
    );
    // \_S3_ is not there; \_S4_ is, and any name can be asked for.
    assert_eq!(find(&t, S3).unwrap().first, None);
    assert_eq!(find(&t, *b"_S4_").unwrap().first.unwrap().1, sleep(4, 0));
}

#[test]
fn every_integer_encoding_is_read() {
    for (elements, want) in [
        (&[0x00, 0x01][..], sleep(0, 1)),
        (&[0x0A, 0x07, 0x0A, 0x07], sleep(7, 7)),
        (&[0x0B, 0x05, 0x00, 0x0C, 0x06, 0, 0, 0], sleep(5, 6)),
        (&[0x0E, 3, 0, 0, 0, 0, 0, 0, 0, 0x01], sleep(3, 1)),
    ] {
        let t = dsdt(&name_package(b"_S5_", 2, elements));
        assert_eq!(s5_of(&t).first.unwrap().1, want, "{elements:x?}");
    }
}

#[test]
fn s5_inside_a_string_or_a_buffer_is_not_the_object() {
    // A Name whose string holds "\x08_S5_..." and a buffer that does too.
    let fake = name_package(b"_S5_", 2, &[0x0A, 0x05, 0x0A, 0x05]);
    let mut string = vec![0x08];
    string.extend(b"STR_");
    string.push(0x0D);
    string.extend(b"_S5_ in text");
    string.push(0);
    let mut buffer = vec![0x08];
    buffer.extend(b"BUF_");
    buffer.push(0x11);
    let mut contents = vec![0x0A, fake.len() as u8];
    contents.extend(&fake);
    buffer.extend(pkg(&contents));
    for aml in [string, buffer] {
        let found = s5_of(&dsdt(&aml));
        assert_eq!(
            (found.how, found.definitions, found.first),
            (How::Walk, 0, None)
        );
    }
}

#[test]
fn a_method_or_a_reference_needs_an_interpreter() {
    let t = dsdt(&method(b"_S5_", &[0xA4, 0x00]));
    assert_eq!(s5_of(&t).first.unwrap().1, Err(Refused::NeedsInterpreter));
    // Name(_S5_, OTHR): a reference, not a package.
    let mut reference = vec![0x08];
    reference.extend(b"_S5_OTHR");
    let t = dsdt(&reference);
    assert_eq!(s5_of(&t).first.unwrap().1, Err(Refused::NeedsInterpreter));
    // A package whose element is a reference.
    let t = dsdt(&name_package(b"_S5_", 2, b"SLPA\x00"));
    assert_eq!(s5_of(&t).first.unwrap().1, Err(Refused::NeedsInterpreter));
    assert_eq!(sleep_type(&[&t], S5), None);
}

#[test]
fn two_definitions_keep_the_first_and_count_both() {
    let mut aml = name_package(b"\\_S5_", 2, &[0x0A, 0x05, 0x0A, 0x05]);
    aml.extend(scope(
        b"_SB_",
        &name_package(b"^_S5_", 2, &[0x0A, 0x07, 0x00]),
    ));
    let found = s5_of(&dsdt(&aml));
    assert_eq!(found.definitions, 2);
    assert_eq!(found.first.unwrap(), (HEADER, sleep(5, 5)));
}

#[test]
fn a_package_of_0_or_1_elements() {
    let t = dsdt(&name_package(b"_S5_", 0, &[]));
    assert_eq!(s5_of(&t).first.unwrap().1, Err(Refused::Empty));
    // One element: SLP_TYPa and SLP_TYPb from its two low bytes.
    let t = dsdt(&name_package(b"_S5_", 1, &[0x0B, 0x05, 0x06]));
    assert_eq!(s5_of(&t).first.unwrap().1, sleep(5, 6));
    let t = dsdt(&name_package(b"_S5_", 1, &[0x0A, 0x05]));
    assert_eq!(s5_of(&t).first.unwrap().1, sleep(5, 0));
    // A count of 4 with one element there.
    let t = dsdt(&name_package(b"_S5_", 4, &[0x0A, 0x03]));
    assert_eq!(s5_of(&t).first.unwrap().1, sleep(3, 0));
}

#[test]
fn a_value_over_7_is_refused() {
    for (elements, value) in [
        (&[0x0A, 0x08, 0x00][..], 8u64),
        (&[0x00, 0x0A, 0xFF], 0xFF),
        (&[0xFF, 0x00], u64::MAX),
        (&[0x0C, 0, 0, 0, 1, 0x00], 1 << 24),
    ] {
        let t = dsdt(&name_package(b"_S5_", 2, elements));
        assert_eq!(s5_of(&t).first.unwrap().1, Err(Refused::TooBig(value)));
    }
    let t = dsdt(&name_package(b"_S5_", 1, &[0x0B, 0x05, 0x08]));
    assert_eq!(s5_of(&t).first.unwrap().1, Err(Refused::TooBig(8)));
}

#[test]
fn a_pkg_length_past_the_table_or_with_reserved_bits_is_refused() {
    // The package says 0x30 bytes; the table ends after 6.
    let mut aml = vec![0x08];
    aml.extend(b"_S5_");
    aml.extend([0x12, 0x30, 0x02, 0x0A, 0x05, 0x00]);
    let found = s5_of(&dsdt(&aml));
    assert_eq!(found.how, How::Scan, "the walk cannot follow it");
    assert_eq!(found.first.unwrap().1, Err(Refused::PastEnd));
    // A 4-byte PkgLength with bits 5:4 set.
    let mut aml = vec![0x08];
    aml.extend(b"_S5_");
    aml.extend([0x12, 0xF7, 0x00, 0x00, 0x00, 0x02, 0x0A, 0x05, 0x00]);
    assert_eq!(
        s5_of(&dsdt(&aml)).first.unwrap().1,
        Err(Refused::ReservedBits)
    );
    // A scope whose PkgLength runs past the table: the scan still finds it.
    let mut aml = vec![0x10, 0x7F];
    aml.extend(b"_SB_");
    aml.extend(name_package(b"_S5_", 2, &[0x0A, 0x05, 0x00]));
    let found = s5_of(&dsdt(&aml));
    assert_eq!(
        (found.how, found.first.unwrap().1),
        (How::Scan, sleep(5, 0))
    );
}

#[test]
fn a_header_claiming_4_gib_or_less_than_itself_is_refused() {
    let mut t = dsdt(&name_package(b"_S5_", 2, &[0x00, 0x00]));
    let have = t.len();
    t[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(
        find(&t, S5),
        Err(Error::BadLength {
            claimed: u64::from(u32::MAX),
            have
        })
    );
    t[4..8].copy_from_slice(&35u32.to_le_bytes());
    assert_eq!(find(&t, S5), Err(Error::BadLength { claimed: 35, have }));
    // A length shorter than the bytes given: only that much is read.
    t[4..8].copy_from_slice(&(HEADER as u32 + 3).to_le_bytes());
    assert_eq!(find(&t, S5).unwrap().first, None);
    assert_eq!(find(b"FACP", S5), Err(Error::NotAml));
    let mut other = t.clone();
    other[..4].copy_from_slice(b"APIC");
    assert_eq!(find(&other, S5), Err(Error::NotAml));
    let ssdt = table(b"SSDT", &name_package(b"_S5_", 2, &[0x0A, 0x05, 0x00]));
    assert_eq!(find(&ssdt, S5).unwrap().first.unwrap().1, sleep(5, 0));
}

#[test]
fn an_unknown_opcode_falls_back_to_the_scan() {
    // Store(One, Local0) at the top level, then \_S5_.
    let mut aml = vec![0x70, 0x01, 0x60];
    aml.extend(name_package(b"\\_S5_", 2, &[0x0A, 0x05, 0x00]));
    let found = s5_of(&dsdt(&aml));
    assert_eq!((found.how, found.definitions), (How::Scan, 1));
    assert_eq!(found.first.unwrap().1, sleep(5, 0));
    // The scan does not take a name not after NameOp.
    let mut aml = vec![0x70, 0x01, 0x60, 0x0D];
    aml.extend(b"_S5_");
    let found = s5_of(&dsdt(&aml));
    assert_eq!((found.how, found.first), (How::Scan, None));
}

#[test]
fn nesting_past_the_depth_falls_back_to_the_scan() {
    // Anchored at the root: an unanchored one this deep is \_SB_..._S5_,
    // not the root's (only_the_root_s_s5_counts).
    let mut aml = name_package(b"\\_S5_", 2, &[0x0A, 0x05, 0x00]);
    for _ in 0..=MAX_DEPTH + 1 {
        aml = scope(b"_SB_", &aml);
    }
    let found = s5_of(&dsdt(&aml));
    assert_eq!(
        (found.how, found.first.unwrap().1),
        (How::Scan, sleep(5, 0))
    );
    let mut aml = name_package(b"_S5_", 2, &[0x0A, 0x05, 0x00]);
    for _ in 0..MAX_DEPTH {
        aml = device(b"DEV_", &aml);
    }
    assert_eq!(s5_of(&dsdt(&aml)).how, How::Walk);
}

#[test]
fn the_dsdt_then_each_ssdt() {
    let none = board(&[]);
    let ssdt = table(
        b"SSDT",
        &name_package(b"_S5_", 2, &[0x0A, 0x07, 0x0A, 0x07]),
    );
    let method_only = dsdt(&method(b"_S5_", &[0xA4, 0x00]));
    assert_eq!(
        sleep_type(&[&none, &method_only, &ssdt], S5),
        Some((Sleep { typ_a: 7, typ_b: 7 }, How::Walk))
    );
    assert_eq!(sleep_type(&[&none], S5), None);
    assert_eq!(sleep_type(&[], S5), None);
}

#[test]
fn a_million_name_ops_are_scanned_in_bounded_time() {
    let t = dsdt(&vec![0x08; 1_000_000]);
    let start = std::time::Instant::now();
    let found = s5_of(&t);
    assert_eq!((found.how, found.first), (How::Scan, None));
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    // And a million bytes of "_S5_" after NameOp: each counted once.
    let mut aml = Vec::new();
    for _ in 0..200_000 {
        aml.push(0x08);
        aml.extend(b"_S5_");
    }
    let found = s5_of(&dsdt(&aml));
    assert_eq!(found.definitions, 200_000);
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
}

#[test]
fn every_cut_and_mutation_returns_and_never_allocates() {
    let t = board(&name_package(b"\\_S5_", 4, &[0x0A, 0x05, 0x00, 0x00, 0x00]));
    truncations(&t, |_, cut| {
        let (_, peak) = peak_alloc(|| find(cut, S5));
        assert_eq!(peak, 0);
    });
    fuzz(&t, 0x5355_5f35, 20_000, |bytes| {
        let (found, peak) = peak_alloc(|| find(bytes, S5));
        assert_eq!(peak, 0);
        if let Ok(found) = found {
            if let Some((at, Ok(sleep))) = found.first {
                assert!(at < bytes.len());
                assert!(sleep.typ_a <= 7 && sleep.typ_b <= 7);
            }
            assert!(found.first.is_some() || found.definitions == 0);
        }
    });
}

#[test]
fn s5_inside_an_if_an_else_or_a_while_is_found_by_the_walk() {
    // If (SS3_) { Name (_S5_, Package (4) {5, 5, 0, 0}) }, as AMI writes it.
    let s5 = name_package(b"_S5_", 4, &[0x0A, 0x05, 0x0A, 0x05, 0x00, 0x00]);
    let t = dsdt(&branch(0xA0, b"SS3_", &s5));
    let found = s5_of(&t);
    assert_eq!((found.how, found.definitions), (How::Walk, 1));
    assert_eq!(found.first.unwrap(), (HEADER + 6, sleep(5, 5)));
    assert_eq!(
        sleep_type(&[&t], S5),
        Some((Sleep { typ_a: 5, typ_b: 5 }, How::Walk))
    );
    // Scope (\) { If (LEqual (OSYS, 0x07DC)) { Noop } Else { If (LAnd
    // (CondRefOf (\_OSI), LNot (And (PWRS, 2, Zero)))) { Name (_S5_, ...) } } }
    let mut test = vec![0x90, 0x5B, 0x12];
    test.extend(b"\\_OSI");
    test.extend([0x00, 0x92, 0x7B]);
    test.extend(b"PWRS");
    test.extend([0x0A, 0x02, 0x00]);
    let inner = branch(0xA0, &test, &name_package(b"_S5_", 2, &[0x0A, 0x07, 0x00]));
    let mut equal = vec![0x93];
    equal.extend(b"OSYS");
    equal.extend([0x0B, 0xDC, 0x07]);
    let mut terms = branch(0xA0, &equal, &[0xA3]);
    terms.extend(branch(0xA1, &[], &inner));
    let found = s5_of(&dsdt(&scope(b"\\\x00", &terms)));
    assert_eq!((found.how, found.definitions), (How::Walk, 1));
    assert_eq!(found.first.unwrap().1, sleep(7, 0));
    // While (One) { Name (_S5_, ...) }: entered the same way.
    let looped = branch(
        0xA2,
        &[0x01],
        &name_package(b"_S5_", 2, &[0x0A, 0x03, 0x00]),
    );
    let found = s5_of(&dsdt(&looped));
    assert_eq!(
        (found.how, found.first.unwrap().1),
        (How::Walk, sleep(3, 0))
    );
}

#[test]
fn an_if_the_walk_cannot_follow_sends_it_to_the_scan_when_it_finds_nothing() {
    // If (\_OSI ("Linux")) { Name (_S5_, ...) }: a call with an argument,
    // which the walk cannot step over.
    let mut predicate = b"\\_OSI".to_vec();
    predicate.push(0x0D);
    predicate.extend(b"Linux\0");
    let s5 = name_package(b"_S5_", 2, &[0x0A, 0x05, 0x0A, 0x05]);
    let found = s5_of(&dsdt(&branch(0xA0, &predicate, &s5)));
    assert_eq!((found.how, found.definitions), (How::Scan, 1));
    assert_eq!(found.first.unwrap().1, sleep(5, 5));
}

#[test]
fn the_scan_takes_no_name_from_a_buffer_or_a_string() {
    // The walk stops at Store (One, Local0); then a buffer, or a string,
    // holds NameOp, "_S5_" and a package of 7s; then the root's \_S5_.
    let fake = name_package(b"_S5_", 2, &[0x0A, 0x07, 0x0A, 0x07]);
    let mut buffer = vec![0x08];
    buffer.extend(b"BUF_");
    buffer.push(0x11);
    let mut contents = vec![0x0A, fake.len() as u8];
    contents.extend(&fake);
    buffer.extend(pkg(&contents));
    let mut string = vec![0x08];
    string.extend(b"STR_");
    string.push(0x0D);
    string.extend(&fake);
    string.push(0);
    for data in [buffer, string] {
        let mut aml = vec![0x70, 0x01, 0x60];
        aml.extend(&data);
        let found = s5_of(&dsdt(&aml));
        assert_eq!(
            (found.how, found.definitions, found.first),
            (How::Scan, 0, None)
        );
        aml.extend(name_package(b"\\_S5_", 2, &[0x0A, 0x05, 0x00]));
        let found = s5_of(&dsdt(&aml));
        assert_eq!((found.how, found.definitions), (How::Scan, 1));
        assert_eq!(found.first.unwrap(), (HEADER + 3 + data.len(), sleep(5, 0)));
    }
}

#[test]
fn sleep_type_says_when_the_scan_found_the_values() {
    let mut aml = vec![0x70, 0x01, 0x60];
    aml.extend(name_package(b"\\_S5_", 2, &[0x0A, 0x05, 0x00]));
    let scanned = dsdt(&aml);
    assert_eq!(
        sleep_type(&[&scanned], S5),
        Some((Sleep { typ_a: 5, typ_b: 0 }, How::Scan))
    );
    let walked = table(b"SSDT", &name_package(b"_S5_", 2, &[0x0A, 0x07, 0x00]));
    assert_eq!(
        sleep_type(&[&walked, &scanned], S5),
        Some((Sleep { typ_a: 7, typ_b: 0 }, How::Walk))
    );
}

#[test]
fn only_the_root_s_s5_counts() {
    // Scope (\_SB_) { Device (PCI0) { Name (_S5_, ...) } }, then
    // Name (\_SB_._S5_, ...), then the root's own.
    let own = name_package(b"_S5_", 2, &[0x0A, 0x07, 0x0A, 0x07]);
    let mut aml = scope(b"\\_SB_", &device(b"PCI0", &own));
    aml.extend(name_package(b"\\\x2E_SB__S5_", 2, &[0x0A, 0x06, 0x00]));
    let root_at = HEADER + aml.len();
    aml.extend(name_package(b"_S5_", 2, &[0x0A, 0x05, 0x00]));
    let found = s5_of(&dsdt(&aml));
    assert_eq!((found.how, found.definitions), (How::Walk, 1));
    assert_eq!(found.first.unwrap(), (root_at, sleep(5, 0)));
    // The scan, after the walk stops at Store (One, Local0), says the same.
    let mut stopped = vec![0x70, 0x01, 0x60];
    stopped.extend(&aml);
    let found = s5_of(&dsdt(&stopped));
    assert_eq!((found.how, found.definitions), (How::Scan, 1));
    assert_eq!(found.first.unwrap(), (root_at + 3, sleep(5, 0)));
    // A device's Method _S5_ is not the root's; Scope (\) is the root, and
    // a device's Name (\_S5_) names the root's.
    let mut aml = device(b"DEV_", &method(b"_S5_", &[0xA4, 0x00]));
    aml.extend(scope(
        b"\\\x00",
        &name_package(b"_S5_", 2, &[0x0A, 0x03, 0x00]),
    ));
    aml.extend(device(
        b"DEV2",
        &name_package(b"\\_S5_", 2, &[0x0A, 0x04, 0x00]),
    ));
    let found = s5_of(&dsdt(&aml));
    assert_eq!((found.how, found.definitions), (How::Walk, 2));
    assert_eq!(found.first.unwrap().1, sleep(3, 0));
    // Past the depth the scan keeps, an unanchored _S5_ is not taken.
    let mut aml = own;
    for _ in 0..=MAX_DEPTH + 1 {
        aml = scope(b"_SB_", &aml);
    }
    let found = s5_of(&dsdt(&aml));
    assert_eq!(
        (found.how, found.definitions, found.first),
        (How::Scan, 0, None)
    );
}
