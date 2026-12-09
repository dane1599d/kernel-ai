//! Definitions under If, Else and While: what the walk evaluates (an
//! integer constant, never a name), and what it reports as conditional.

#[path = "../../testkit/hostile.rs"]
mod hostile;

mod build;

use amlscan::{HEADER, How, S3, S5, Sleep, sleep_type};
use build::*;

fn if_(predicate: &[u8], terms: &[u8]) -> Vec<u8> {
    branch(0xA0, predicate, terms)
}

fn else_(terms: &[u8]) -> Vec<u8> {
    branch(0xA1, &[], terms)
}

/// Name (_S5_, Package (4) {a, b, 0, 0}).
fn s5(a: u8, b: u8) -> Vec<u8> {
    name_package(b"_S5_", 4, &[0x0A, a, 0x0A, b, 0x00, 0x00])
}

/// Name (_S3_, Package (4) {5, 0, 0, 0}).
fn s3() -> Vec<u8> {
    name_package(b"_S3_", 4, &[0x0A, 0x05, 0x00, 0x00, 0x00])
}

/// \_OSI ("Linux"): a call with an argument, which the walk cannot follow.
fn osi() -> Vec<u8> {
    let mut call = b"\\_OSI".to_vec();
    call.push(0x0D);
    call.extend(b"Linux\0");
    call
}

/// What `name` is in a DSDT of `aml`, the first definition's values only.
fn values(aml: &[u8], name: [u8; 4]) -> (How, u32, Option<Result<Sleep, amlscan::Refused>>) {
    values_in(&dsdt(aml), name)
}

/// What `name` is in `table`, the first definition's values only.
fn values_in(table: &[u8], name: [u8; 4]) -> (How, u32, Option<Result<Sleep, amlscan::Refused>>) {
    let (how, definitions, first) = said(found(table, name));
    (how, definitions, first.map(|(_, values)| values))
}

fn walk(a: u8, b: u8) -> Option<(Sleep, How)> {
    Some((Sleep { typ_a: a, typ_b: b }, How::Walk))
}

fn conditional(a: u8, b: u8) -> Option<(Sleep, How)> {
    Some((Sleep { typ_a: a, typ_b: b }, How::Conditional))
}

#[test]
fn an_if_and_its_else_each_defining_it_are_conditional() {
    // If (OSFL) {Name (_S5_, {5, 5, 0, 0})} Else {Name (_S5_, {7, 7, 0, 0})}:
    // which holds depends on OSFL.
    let mut either = if_(b"OSFL", &s5(5, 5));
    either.extend(else_(&s5(7, 7)));
    assert_eq!(
        values(&either, S5),
        (How::Conditional, 2, Some(sleep(5, 5)))
    );
    assert_eq!(
        sleep_type(&[&dsdt(&either)], S5),
        Some((Sleep { typ_a: 5, typ_b: 5 }, How::Conditional))
    );
    // If (Zero), If (One) or If (Ones): the walk evaluates the If, and
    // takes the Else when it fails. Name (OSFL, Zero) or One before If
    // (OSFL) is not evaluated: it is conditional.
    for (flag, want) in [(0x00, (7, 7)), (0x01, (5, 5)), (0xFF, (5, 5))] {
        let mut named = name(b"OSFL", &[flag]);
        named.extend(&either);
        assert_eq!(
            values(&named, S5),
            (How::Conditional, 2, Some(sleep(5, 5))),
            "{named:x?}"
        );
        assert_eq!(sleep_type(&[&dsdt(&named)], S5), conditional(5, 5));
        let mut constant = if_(&[flag], &s5(5, 5));
        constant.extend(else_(&s5(7, 7)));
        assert_eq!(
            values(&constant, S5),
            (How::Walk, 1, Some(sleep(want.0, want.1))),
            "{constant:x?}"
        );
        assert_eq!(sleep_type(&[&dsdt(&constant)], S5), walk(want.0, want.1));
    }
    // An Else after anything but an If the walk evaluated is conditional.
    let mut apart = name(b"OSFL", &[0x00]);
    apart.extend(if_(b"OSFL", &[0xA3]));
    apart.push(0xA3);
    apart.extend(else_(&s5(7, 7)));
    assert_eq!(values(&apart, S5), (How::Conditional, 1, Some(sleep(7, 7))));
    // A definition after an If it cannot tell, and not under it, is not.
    let mut after = if_(b"OSFL", &[0xA3]);
    after.extend(s5(5, 0));
    assert_eq!(values(&after, S5), (How::Walk, 1, Some(sleep(5, 0))));
}

#[test]
fn a_branch_the_walk_cannot_follow_makes_it_conditional() {
    // If (\_OSI ("Linux")) {Name (_S5_, {7, 7})} Else {Name (_S5_, {5, 5})}:
    // the If is unseen, and the Else may not run.
    let mut aml = if_(&osi(), &s5(7, 7));
    aml.extend(else_(&s5(5, 5)));
    assert_eq!(values(&aml, S5), (How::Conditional, 1, Some(sleep(5, 5))));
    assert_eq!(
        sleep_type(&[&dsdt(&aml)], S5),
        Some((Sleep { typ_a: 5, typ_b: 5 }, How::Conditional))
    );
    // Name (_S5_, {5, 0}), then that If: the walk's definition stands, not
    // the scan's, but the unseen If may define it too.
    let mut aml = s5(5, 0);
    aml.extend(if_(&osi(), &s5(7, 7)));
    assert_eq!(
        said(found(&dsdt(&aml), S5)),
        (How::Conditional, 1, Some((HEADER, sleep(5, 0))))
    );
}

#[test]
fn what_a_branch_that_stops_the_walk_defined_is_dropped() {
    // If (OSFL) {Name (_S5_, {7, 7}) Store (One, Local0)} Name (_S5_, {5, 5})
    // and the same under If (One): the If's definition is not kept.
    for predicate in [&b"OSFL"[..], &[0x01]] {
        let mut stops = s5(7, 7);
        stops.extend(STORE);
        let mut aml = if_(predicate, &stops);
        let at = HEADER + aml.len();
        aml.extend(s5(5, 5));
        assert_eq!(
            said(found(&dsdt(&aml), S5)),
            (How::Conditional, 1, Some((at, sleep(5, 5))))
        );
    }
}

#[test]
fn every_predicate_form_is_stepped_over() {
    let mut forms: Vec<Vec<u8>> = vec![
        // LOr (OSFL, OSF2), LGreater (OSYS, 0x07D0), LLess (OSYS, 0x07D0).
        [&[0x91][..], b"OSFL", b"OSF2"].concat(),
        [&[0x94][..], b"OSYS", &[0x0B, 0xD0, 0x07]].concat(),
        [&[0x95][..], b"OSYS", &[0x0B, 0xD0, 0x07]].concat(),
        // Or (OSFL, 2, Zero), And (OSFL, 2, Local0).
        [&[0x7D][..], b"OSFL", &[0x0A, 0x02, 0x00]].concat(),
        [&[0x7B][..], b"OSFL", &[0x0A, 0x02, 0x60]].concat(),
        // LAnd (LEqual (OSYS, 0x07DC), LNot (CondRefOf (\_OSI, Local1))).
        [
            &[0x90, 0x93][..],
            b"OSYS",
            &[0x0B, 0xDC, 0x07, 0x92, 0x5B, 0x12],
            b"\\_OSI",
            &[0x61],
        ]
        .concat(),
    ];
    // Local0 to Local7 and Arg0 to Arg6.
    forms.extend((0x60..=0x6E).map(|local| vec![local]));
    for predicate in forms {
        assert_eq!(
            values(&if_(&predicate, &s5(5, 0)), S5),
            (How::Conditional, 1, Some(sleep(5, 0))),
            "{predicate:x?}"
        );
    }
}

/// AMI's pattern: Name (SS1_, Zero) Name (SS3_, `ss3`) If (SS1_) {Name
/// (_S1_, ...)} If (SS3_) {Name (_S3_, ...)} Name (_S5_, ...), with `ahead`
/// between the Names and the Ifs.
fn ami(ss3: Option<u8>, ahead: &[u8]) -> Vec<u8> {
    let mut aml = name(b"SS1_", &[0x00]);
    if let Some(ss3) = ss3 {
        aml.extend(name(b"SS3_", &[ss3]));
    }
    aml.extend(ahead);
    aml.extend(if_(
        b"SS1_",
        &name_package(b"_S1_", 4, &[0x01, 0x00, 0x00, 0x00]),
    ));
    aml.extend(if_(b"SS3_", &s3()));
    aml.extend(name_package(b"_S5_", 4, &[0x0A, 0x07, 0x00, 0x00, 0x00]));
    aml
}

#[test]
fn ami_s_s3_is_conditional_whatever_its_flag() {
    // SS3_ Zero or One: the walk does not evaluate If (SS3_), so \_S3_ is
    // conditional either way.
    let off = ami(Some(0x00), &[]);
    assert_eq!(values(&off, S3), (How::Conditional, 1, Some(sleep(5, 0))));
    assert_eq!(sleep_type(&[&dsdt(&off)], S3), conditional(5, 0));
    let on = ami(Some(0x01), &[]);
    assert_eq!(values(&on, S3), (How::Conditional, 1, Some(sleep(5, 0))));
    assert_eq!(sleep_type(&[&dsdt(&on)], S3), conditional(5, 0));
    // No SS3_ in the table: the same.
    assert_eq!(
        values(&ami(None, &[]), S3),
        (How::Conditional, 1, Some(sleep(5, 0)))
    );
    // \_S5_ is the same in each.
    for aml in [off, on, ami(None, &[])] {
        assert_eq!(values(&aml, S5), (How::Walk, 1, Some(sleep(7, 0))));
    }
}

#[test]
fn aml_that_may_run_a_method_leaves_a_later_name_walked() {
    // A predicate the walk cannot evaluate, or an OperationRegion offset
    // that is not a constant, may call a method that stores to SS3_. The
    // walk evaluates no flag, so If (SS3_) is conditional whatever comes
    // before it; \_S5_ after it is under no condition, and is the walk's
    // unless a branch the walk could not follow came before.
    let mut equal = vec![0x93];
    equal.extend(b"OSYS");
    equal.extend([0x0B, 0xDC, 0x07]);
    let mut region = vec![0x5B, 0x80];
    region.extend(b"GNVS\x00GNVA");
    region.extend([0x0A, 0x10]);
    for ahead in [if_(&equal, &[0xA3]), region] {
        assert_eq!(
            values(&ami(Some(0x00), &ahead), S3),
            (How::Conditional, 1, Some(sleep(5, 0))),
            "{ahead:x?}"
        );
        assert_eq!(
            values(&ami(Some(0x00), &ahead), S5),
            (How::Walk, 1, Some(sleep(7, 0))),
            "{ahead:x?}"
        );
    }
    // A branch the walk could not follow may have too: here an If (One)
    // that stores. SS3_ Zero would drop the If (SS3_); not evaluated, the
    // definition in it is the walk's, as Conditional, not the scan's.
    let mut stores = if_(&[0x01], &STORE);
    stores.extend(ami(Some(0x00), &[]));
    assert_eq!(
        values(&stores, S3),
        (How::Conditional, 1, Some(sleep(5, 0)))
    );
    // It may have defined \_S5_ too.
    assert_eq!(
        values(&stores, S5),
        (How::Conditional, 1, Some(sleep(7, 0)))
    );
    // An OperationRegion of constants, or of a flag, calls nothing, but the
    // walk does not evaluate If (SS3_) either way.
    let mut constants = vec![0x5B, 0x80];
    constants.extend(b"GNVS\x00");
    constants.extend([0x0C, 0x00, 0xA0, 0xE3, 0x7A, 0x0A, 0x10]);
    let mut known = vec![0x5B, 0x80];
    known.extend(b"GNVS\x00SS1_");
    known.extend([0x0A, 0x10]);
    for ahead in [constants, known] {
        assert_eq!(
            values(&ami(Some(0x00), &ahead), S3),
            (How::Conditional, 1, Some(sleep(5, 0))),
            "{ahead:x?}"
        );
        assert_eq!(
            values(&ami(Some(0x00), &ahead), S5),
            (How::Walk, 1, Some(sleep(7, 0))),
            "{ahead:x?}"
        );
    }
}

#[test]
fn no_root_name_is_a_flag() {
    let unknown = (How::Conditional, 1, Some(sleep(5, 0)));
    // Name (SS3_, Zero) in a While, or in Scope (\_SB) (\_SB.SS3_), or
    // holding a package: not a flag the walk knows.
    let mut looped = branch(0xA2, &[0x01], &name(b"SS3_", &[0x00]));
    looped.extend(if_(b"SS3_", &s3()));
    let mut scoped = scope(b"\\_SB_", &name(b"SS3_", &[0x00]));
    scoped.extend(if_(b"SS3_", &s3()));
    let mut package = name_package(b"SS3_", 1, &[0x00]);
    package.extend(if_(b"SS3_", &s3()));
    for aml in [looped, scoped, package] {
        assert_eq!(values(&aml, S3), unknown, "{aml:x?}");
    }
    // Name (SS3_, Zero) then Name (SS3_, One): not evaluated either.
    let mut twice = name(b"SS3_", &[0x00]);
    twice.extend(name(b"SS3_", &[0x01]));
    twice.extend(if_(b"SS3_", &s3()));
    assert_eq!(values(&twice, S3), unknown);
    // While (One) {Name (SS3_, One)} then Name (SS3_, Zero): the first may
    // have been made, so the second is not known to hold.
    let mut first_looped = branch(0xA2, &[0x01], &name(b"SS3_", &[0x01]));
    first_looped.extend(name(b"SS3_", &[0x00]));
    first_looped.extend(if_(b"SS3_", &s3()));
    assert_eq!(values(&first_looped, S3), unknown);
    // If (SS3_) in Scope (\_SB) may name \_SB.SS3_; If (\SS3_) names the
    // root's, but is not evaluated either. Each holds Name (\_S3_, ...).
    let root_s3 = name_package(b"\\_S3_", 4, &[0x0A, 0x05, 0x00, 0x00, 0x00]);
    let mut relative = name(b"SS3_", &[0x00]);
    relative.extend(scope(b"\\_SB_", &if_(b"SS3_", &root_s3)));
    assert_eq!(values(&relative, S3), unknown);
    let mut anchored = name(b"SS3_", &[0x00]);
    anchored.extend(scope(b"\\_SB_", &if_(b"\\SS3_", &root_s3)));
    assert_eq!(values(&anchored, S3), unknown);
}

#[test]
fn however_many_names_come_before_a_constant_if_is_evaluated() {
    // 31 or 32 Names before Name (SS3_, Zero): the walk keeps no flag, so
    // cannot tell whether If (SS3_) holds.
    for (before, want) in [
        (31, (How::Conditional, 1, Some(sleep(5, 0)))),
        (32, (How::Conditional, 1, Some(sleep(5, 0)))),
    ] {
        let mut aml = Vec::new();
        for n in 0..before {
            let seg = format!("N{n:03}");
            aml.extend(name(seg.as_bytes(), &[0x01]));
        }
        aml.extend(name(b"SS3_", &[0x00]));
        aml.extend(if_(b"SS3_", &s3()));
        assert_eq!(values(&aml, S3), want, "{before} before");
    }
    // If (Zero) {Name (_S5_, {7, 7})} Else {Name (_S5_, {5, 5})} after 31,
    // 64, 65 or 2000 Names: the walk keeps no names, so none is past what
    // it keeps, and the constant is evaluated.
    for before in [31, 64, 65, 2000] {
        let mut aml = Vec::new();
        for n in 0..before {
            let seg = format!("N{n:03X}");
            aml.extend(name(seg.as_bytes(), &[0x01]));
        }
        aml.extend(if_(&[0x00], &s5(7, 7)));
        aml.extend(else_(&s5(5, 5)));
        assert_eq!(
            values(&aml, S5),
            (How::Walk, 1, Some(sleep(5, 5))),
            "{before} before"
        );
    }
}

#[test]
fn a_definition_the_walk_stepped_over_before_it_stopped_stands() {
    // Name (_S5_, {5, 0}), then Store (One, Local0): the walk's, not the
    // scan's.
    let mut aml = s5(5, 0);
    aml.extend(STORE);
    assert_eq!(
        said(found(&dsdt(&aml), S5)),
        (How::Walk, 1, Some((HEADER, sleep(5, 0))))
    );
    assert_eq!(sleep_type(&[&dsdt(&aml)], S5), walk(5, 0));
    // Another past the stop: the scan counts it.
    aml.extend(name_package(b"\\_S5_", 2, &[0x0A, 0x07, 0x0A, 0x07]));
    assert_eq!(
        said(found(&dsdt(&aml), S5)),
        (How::Conditional, 2, Some((HEADER, sleep(5, 0))))
    );
}

/// If (OSFL) {Name (_S5_, {7, 7, 0, 0})} Else {Name (_S5_, {5, 5, 0, 0})}.
fn either() -> Vec<u8> {
    let mut aml = if_(b"OSFL", &s5(7, 7));
    aml.extend(else_(&s5(5, 5)));
    aml
}

/// A DSDT of `aml` whose header gives revision `revision`.
fn revised(aml: &[u8], revision: u8) -> Vec<u8> {
    let mut table = dsdt(aml);
    table[8] = revision;
    table
}

#[test]
fn a_constant_whose_truth_depends_on_the_width_is_not_evaluated() {
    // QWordConst 0x1_0000_0000: Zero as 32 bits, as ACPICA reads it in a
    // table of revision 0 or 1, and maybe in every table after a DSDT of
    // revision 1; One as 64. So the walk evaluates it in no table.
    let big = [0x0E, 0, 0, 0, 0, 1, 0, 0, 0];
    // If (0x100000000) {Name (_S5_, {7, 7})} Else {Name (_S5_, {5, 5})},
    // and If (0x100000000) {Noop} Else {Name (_S5_, {5, 5})}.
    let mut both = if_(&big, &s5(7, 7));
    both.extend(else_(&s5(5, 5)));
    let mut no_if = if_(&big, &[0xA3]);
    no_if.extend(else_(&s5(5, 5)));
    let both_ways = (How::Conditional, 2, Some(sleep(7, 7)));
    let else_only = (How::Conditional, 1, Some(sleep(5, 5)));
    for (revision, both_want, no_if_want) in [
        (0, both_ways, else_only),
        (1, both_ways, else_only),
        (2, both_ways, else_only),
    ] {
        assert_eq!(
            values_in(&revised(&both, revision), S5),
            both_want,
            "revision {revision}"
        );
        assert_eq!(
            values_in(&revised(&no_if, revision), S5),
            no_if_want,
            "revision {revision}"
        );
    }
    // Ones is 0xFFFF_FFFF in a table of revision 1, and holds. Name (OSFL,
    // 0x100000000) before If (OSFL) is evaluated in neither.
    let mut ones = if_(&[0xFF], &s5(7, 7));
    ones.extend(else_(&s5(5, 5)));
    let mut named = name(b"OSFL", &big);
    named.extend(either());
    for revision in [1, 2] {
        assert_eq!(
            values_in(&revised(&ones, revision), S5),
            (How::Walk, 1, Some(sleep(7, 7))),
            "revision {revision}"
        );
        assert_eq!(
            values_in(&revised(&named, revision), S5),
            (How::Conditional, 2, Some(sleep(7, 7))),
            "revision {revision}"
        );
        assert_eq!(
            sleep_type(&[&revised(&named, revision)], S5),
            conditional(7, 7)
        );
    }
    // 0x1_0000_0001 holds, and a QWordConst of zero fails, at either width.
    let mut odd = if_(&[0x0E, 1, 0, 0, 0, 1, 0, 0, 0], &s5(7, 7));
    odd.extend(else_(&s5(5, 5)));
    let mut zero = if_(&[0x0E, 0, 0, 0, 0, 0, 0, 0, 0], &s5(7, 7));
    zero.extend(else_(&s5(5, 5)));
    for revision in [1, 2] {
        assert_eq!(
            values_in(&revised(&odd, revision), S5),
            (How::Walk, 1, Some(sleep(7, 7))),
            "revision {revision}"
        );
        assert_eq!(
            values_in(&revised(&zero, revision), S5),
            (How::Walk, 1, Some(sleep(5, 5))),
            "revision {revision}"
        );
    }
    // A DSDT of revision 1, then an SSDT of revision 2 holding `both`.
    let mut ssdt = table(b"SSDT", &both);
    ssdt[8] = 2;
    assert_eq!(
        sleep_type(&[&revised(&[0xA3], 1), &ssdt], S5),
        conditional(7, 7)
    );
}

#[test]
fn an_else_pairs_with_the_if_just_before_it_in_its_term_list() {
    // If (One) {} Scope (\) {If (Zero) {}} Else {Name (_S5_, {7, 7})} Name
    // (_S5_, {5, 5}): the Else comes after a Scope, so the walk does not
    // tell whether it runs. The firmware's here is (7, 7).
    let mut across = if_(&[0x01], &[]);
    across.extend(scope(b"\\\x00", &if_(&[0x00], &[])));
    across.extend(else_(&s5(7, 7)));
    across.extend(s5(5, 5));
    assert_eq!(
        values(&across, S5),
        (How::Conditional, 2, Some(sleep(7, 7)))
    );
    // If (One) {} While (Zero) {} Else {Name (_S5_, {5, 5})}: a While is no
    // If, and the Else may not run (the firmware's has no \_S5_).
    let mut looped = if_(&[0x01], &[]);
    looped.extend(branch(0xA2, &[0x00], &[]));
    looped.extend(else_(&s5(5, 5)));
    assert_eq!(
        values(&looped, S5),
        (How::Conditional, 1, Some(sleep(5, 5)))
    );
}

#[test]
fn a_name_may_not_be_the_first_object_of_its_name() {
    // A Method, a field unit or an Alias named OSFL before Name (OSFL,
    // One): the Name fails as the table loads. Or Scope (OSFL) after it,
    // which ACPICA retypes. Then either: If (OSFL) is not the Name's One,
    // and the walk evaluates no name.
    // OperationRegion (GNVS, SystemMemory, 0xBFEBE000, 0x10) and Field
    // (GNVS, ByteAcc, NoLock, Preserve) {OSFL, 8}.
    let mut field = vec![0x5B, 0x80];
    field.extend(b"GNVS\x00");
    field.extend([0x0C, 0x00, 0xE0, 0xEB, 0xBF, 0x0A, 0x10]);
    field.extend([0x5B, 0x81]);
    field.extend(pkg(b"GNVS\x01OSFL\x08"));
    let one = name(b"OSFL", &[0x01]);
    for (what, ahead) in [
        (
            "Method (OSFL) {Return (Zero)}",
            [method(b"OSFL", &[0xA4, 0x00]), one.clone()].concat(),
        ),
        ("Field (GNVS) {OSFL, 8}", [field, one.clone()].concat()),
        (
            "Name (FOO_, Zero) Alias (FOO_, OSFL)",
            [
                name(b"FOO_", &[0x00]),
                op(&[0x06], b"FOO_OSFL", &[]),
                one.clone(),
            ]
            .concat(),
        ),
        (
            "Scope (OSFL) {}",
            [one.clone(), scope(b"OSFL", &[])].concat(),
        ),
    ] {
        let aml = [ahead, either()].concat();
        assert_eq!(
            values(&aml, S5),
            (How::Conditional, 2, Some(sleep(7, 7))),
            "{what}"
        );
    }
    // Name (OSFL, Zero) in the DSDT, and Name (OSFL, One) then either in an
    // SSDT: the SSDT loads after the DSDT, so its Name fails.
    let first = dsdt(&name(b"OSFL", &[0x00]));
    let second = table(b"SSDT", &[one, either()].concat());
    assert_eq!(sleep_type(&[&first, &second], S5), conditional(7, 7));
}

#[test]
fn a_method_that_runs_as_the_table_loads_is_not_followed() {
    // Name (OSFL, One), Method (MTHA) {Store (Zero, \OSFL) Return (4)},
    // then a Buffer's size, a VarPackage's count or a BankField's value
    // that calls MTHA, then either: OSFL is Zero by If (OSFL).
    let mut code = vec![0x70, 0x00];
    code.extend(b"\\OSFL");
    code.extend([0xA4, 0x0A, 0x04]);
    let runs = [name(b"OSFL", &[0x01]), method(b"MTHA", &code)].concat();
    // Name (BUF0, Buffer (MTHA) {}), Name (PKG0, VarPackage (MTHA) {}).
    let buffer = name(b"BUF0", &[&[0x11][..], &pkg(b"MTHA")].concat());
    let package = name(b"PKG0", &[&[0x13][..], &pkg(b"MTHA")].concat());
    // OperationRegion (REG0, SystemIO, 0x80, 0x10), Field (REG0, ByteAcc,
    // NoLock, Preserve) {BNK0, 8} and BankField (REG0, BNK0, MTHA, ByteAcc,
    // NoLock, Preserve) {FLD0, 8}.
    let mut bank = vec![0x5B, 0x80];
    bank.extend(b"REG0\x01\x0A\x80\x0A\x10");
    bank.extend([0x5B, 0x81]);
    bank.extend(pkg(b"REG0\x01BNK0\x08"));
    bank.extend([0x5B, 0x87]);
    bank.extend(pkg(b"REG0BNK0MTHA\x01FLD0\x08"));
    for (what, call) in [
        ("Buffer", buffer),
        ("VarPackage", package),
        ("BankField", bank),
    ] {
        let aml = [runs.clone(), call, either()].concat();
        assert_eq!(
            values(&aml, S5),
            (How::Conditional, 2, Some(sleep(7, 7))),
            "{what}"
        );
    }
}

#[test]
fn an_if_the_walk_evaluates_inside_one_it_does_not_is_conditional() {
    // If (LEqual (OSYS, 0x07DC)) {If (One) {Name (_S5_, {7, 7})}}: the
    // outer If may fail. So may a While (One) around If (One), and the
    // outer If around If (Zero) {Noop} Else {Name (_S5_, {7, 7})}.
    let mut equal = vec![0x93];
    equal.extend(b"OSYS");
    equal.extend([0x0B, 0xDC, 0x07]);
    let mut zero_else = if_(&[0x00], &[0xA3]);
    zero_else.extend(else_(&s5(7, 7)));
    for aml in [
        if_(&equal, &if_(&[0x01], &s5(7, 7))),
        branch(0xA2, &[0x01], &if_(&[0x01], &s5(7, 7))),
        if_(&equal, &zero_else),
    ] {
        assert_eq!(
            values(&aml, S5),
            (How::Conditional, 1, Some(sleep(7, 7))),
            "{aml:x?}"
        );
    }
}
