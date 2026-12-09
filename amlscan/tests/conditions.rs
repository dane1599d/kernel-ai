//! Definitions under If, Else and While: what the walk evaluates, and what
//! it reports as conditional.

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
    let (how, definitions, first) = said(found(&dsdt(aml), name));
    (how, definitions, first.map(|(_, values)| values))
}

fn walk(a: u8, b: u8) -> Option<(Sleep, How)> {
    Some((Sleep { typ_a: a, typ_b: b }, How::Walk))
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
    // Name (OSFL, Zero) or One before it, or If (Zero) or If (One): the
    // walk evaluates the If, and takes the Else when it fails.
    for (flag, want) in [(0x00, (7, 7)), (0x01, (5, 5)), (0xFF, (5, 5))] {
        let mut named = name(b"OSFL", &[flag]);
        named.extend(&either);
        let mut constant = if_(&[flag], &s5(5, 5));
        constant.extend(else_(&s5(7, 7)));
        for aml in [named, constant] {
            assert_eq!(
                values(&aml, S5),
                (How::Walk, 1, Some(sleep(want.0, want.1))),
                "{aml:x?}"
            );
            assert_eq!(sleep_type(&[&dsdt(&aml)], S5), walk(want.0, want.1));
        }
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
fn ami_s_s3_is_there_when_its_flag_is_set() {
    // SS3_ Zero: no \_S3_ at all; One: \_S3_, by the walk.
    let off = ami(Some(0x00), &[]);
    assert_eq!(values(&off, S3), (How::Walk, 0, None));
    assert_eq!(sleep_type(&[&dsdt(&off)], S3), None);
    let on = ami(Some(0x01), &[]);
    assert_eq!(values(&on, S3), (How::Walk, 1, Some(sleep(5, 0))));
    assert_eq!(sleep_type(&[&dsdt(&on)], S3), walk(5, 0));
    // No SS3_ in the table: the walk cannot tell.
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
fn a_flag_is_not_evaluated_once_aml_may_have_changed_it() {
    // A predicate the walk cannot evaluate, or an OperationRegion offset
    // that is not a constant, may call a method that stores to SS3_.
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
    // An OperationRegion of constants, or of a flag the walk knows, is no
    // call.
    let mut constants = vec![0x5B, 0x80];
    constants.extend(b"GNVS\x00");
    constants.extend([0x0C, 0x00, 0xA0, 0xE3, 0x7A, 0x0A, 0x10]);
    let mut known = vec![0x5B, 0x80];
    known.extend(b"GNVS\x00SS1_");
    known.extend([0x0A, 0x10]);
    for ahead in [constants, known] {
        assert_eq!(
            values(&ami(Some(0x00), &ahead), S3),
            (How::Walk, 0, None),
            "{ahead:x?}"
        );
    }
}

#[test]
fn only_the_first_root_name_under_no_condition_is_a_flag() {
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
    // Name (SS3_, Zero) then Name (SS3_, One): the first holds.
    let mut twice = name(b"SS3_", &[0x00]);
    twice.extend(name(b"SS3_", &[0x01]));
    twice.extend(if_(b"SS3_", &s3()));
    assert_eq!(values(&twice, S3), (How::Walk, 0, None));
    // While (One) {Name (SS3_, One)} then Name (SS3_, Zero): the first may
    // have been made, so the second is not known to hold.
    let mut first_looped = branch(0xA2, &[0x01], &name(b"SS3_", &[0x01]));
    first_looped.extend(name(b"SS3_", &[0x00]));
    first_looped.extend(if_(b"SS3_", &s3()));
    assert_eq!(values(&first_looped, S3), unknown);
    // If (SS3_) in Scope (\_SB) may name \_SB.SS3_; If (\SS3_) names the
    // root's. Each holds Name (\_S3_, ...).
    let root_s3 = name_package(b"\\_S3_", 4, &[0x0A, 0x05, 0x00, 0x00, 0x00]);
    let mut relative = name(b"SS3_", &[0x00]);
    relative.extend(scope(b"\\_SB_", &if_(b"SS3_", &root_s3)));
    assert_eq!(values(&relative, S3), unknown);
    let mut anchored = name(b"SS3_", &[0x00]);
    anchored.extend(scope(b"\\_SB_", &if_(b"\\SS3_", &root_s3)));
    assert_eq!(values(&anchored, S3), (How::Walk, 0, None));
}

#[test]
fn the_walk_keeps_32_flags() {
    // 31 Names before Name (SS3_, Zero): it is kept, and the If (SS3_)
    // fails. 32 before it: it is not, and the walk cannot tell.
    for (before, want) in [
        (31, (How::Walk, 0, None)),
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
