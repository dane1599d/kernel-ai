//! Budgets beyond one partition: each site's partitions and code units, the
//! area's memory bound, and the code units a document's event queue keeps
//! alive.

mod common;
#[path = "../../testkit/hostile.rs"]
mod hostile;

use common::*;
use kaistorage::{Area, Doc, Error, Limits};

type Site = (&'static str, &'static str);

/// Origins of two sites: three of "a.example" and two of "b.example".
const A1: Site = ("a.example", "https://a.example");
const A2: Site = ("a.example", "https://x.a.example");
const A3: Site = ("a.example", "https://y.a.example");
const B1: Site = ("b.example", "https://b.example");
const B2: Site = ("b.example", "https://x.b.example");
const ALL: [Site; 5] = [A1, A2, A3, B1, B2];

/// An area with one document per key, Doc(i) for ALL[i].
fn sites(limits: Limits) -> Area<Site> {
    url();
    let mut a = Area::new(limits);
    for (i, k) in ALL.iter().enumerate() {
        a.attach(Doc(i as u64), *k).unwrap();
    }
    a
}

#[test]
fn each_site_has_its_own_partition_budget() {
    let mut a = sites(Limits {
        max_site_partitions: 2,
        ..Limits::default()
    });
    a.set(Doc(0), &url(), &[1], &[]).unwrap();
    a.set(Doc(1), &url(), &[1], &[]).unwrap();
    assert_eq!(a.set(Doc(2), &url(), &[1], &[]), Err(Error::QuotaExceeded));
    // Another site is not held back by a.example, and can't tell it is full.
    a.set(Doc(3), &url(), &[1], &[]).unwrap();
    a.set(Doc(4), &url(), &[1], &[]).unwrap();
    // The site's own partitions still take writes.
    a.set(Doc(0), &url(), &[2], &[3]).unwrap();
    // An emptied partition gives its place back.
    a.clear(Doc(0), &url()).unwrap();
    a.set(Doc(2), &url(), &[1], &[]).unwrap();
    // Copy and restore are held to it too.
    assert_eq!(a.copy(&B1, A1), Err(Error::QuotaExceeded));
    let blob = a.export(&B1);
    assert_eq!(a.restore(A1, &blob), Err(kaistorage::BlobError::Quota));
    a.copy(&B1, A2).unwrap();
}

#[test]
fn each_site_has_its_own_unit_budget() {
    let limits = Limits {
        quota: 10,
        site_quota: 25,
        ..Limits::default()
    };
    let mut a = sites(limits);
    a.set(Doc(0), &url(), &[9], &[0; 9]).unwrap();
    a.set(Doc(1), &url(), &[0; 10], &[]).unwrap();
    // Within its own quota, but past a.example's 25.
    assert_eq!(
        a.set(Doc(2), &url(), &[0; 6], &[]),
        Err(Error::QuotaExceeded)
    );
    assert_eq!(a.used(&A3), 0);
    a.set(Doc(2), &url(), &[0; 5], &[]).unwrap();
    // b.example has all of its own.
    a.set(Doc(3), &url(), &[0; 10], &[]).unwrap();
    a.set(Doc(4), &url(), &[0; 10], &[]).unwrap();
    // A value that shrinks always fits, and gives its units back.
    a.set(Doc(0), &url(), &[9], &[0]).unwrap();
    a.set(Doc(2), &url(), &[0; 5], &[1; 5]).unwrap();
    assert_eq!(a.used_total(), 2 + 10 + 10 + 20);
}

#[test]
fn the_area_quota_bounds_every_site_together() {
    let limits = Limits {
        quota: 10,
        area_quota: 30,
        ..Limits::default()
    };
    let mut a = sites(limits);
    a.set(Doc(0), &url(), &[0; 10], &[]).unwrap();
    a.set(Doc(3), &url(), &[0; 10], &[]).unwrap();
    a.set(Doc(1), &url(), &[0; 10], &[]).unwrap();
    assert_eq!(a.set(Doc(4), &url(), &[1], &[]), Err(Error::QuotaExceeded));
    assert_eq!(a.used_total(), 30);
    a.remove(Doc(1), &url(), &[0; 10]).unwrap();
    a.set(Doc(4), &url(), &[1], &[]).unwrap();
    assert_eq!(a.used_total(), 21);
}

#[test]
fn every_change_keeps_the_sums_true() {
    let limits = Limits {
        quota: 20,
        max_entries: 6,
        max_site_partitions: 2,
        site_quota: 30,
        max_partitions: 4,
        area_quota: 50,
        ..Limits::default()
    };
    let mut a = sites(limits);
    let mut rng = hostile::XorShift::new(0x5173);
    for _ in 0..50_000 {
        let i = rng.below(ALL.len());
        let doc = Doc(i as u64);
        let key = [rng.below(4) as u16];
        let value = vec![7u16; rng.below(12)];
        match rng.below(12) {
            0 => {
                let _ = a.clear(doc, &url());
            }
            1 => drop(a.copy(&ALL[i], ALL[rng.below(ALL.len())])),
            2 => {
                let site = ALL[rng.below(ALL.len())].0;
                a.clear_site_data(|k| k.0 == site);
            }
            3 => {
                let blob = a.export(&ALL[rng.below(ALL.len())]);
                let _ = a.restore(ALL[i], &blob);
            }
            4 | 5 => drop(a.remove(doc, &url(), &key)),
            _ => drop(a.set(doc, &url(), &key, &value)),
        }
        let sum: usize = ALL.iter().map(|k| a.used(k)).sum();
        assert_eq!(a.used_total(), sum);
        assert!(sum <= limits.area_quota);
        for site in ["a.example", "b.example"] {
            let of: Vec<_> = ALL
                .iter()
                .filter(|k| k.0 == site && a.used(k) > 0)
                .collect();
            assert!(of.len() <= limits.max_site_partitions);
            assert!(of.iter().map(|k| a.used(k)).sum::<usize>() <= limits.site_quota);
        }
    }
    // Emptied, every budget is whole again.
    a.clear_site_data(|_| true);
    assert_eq!(a.used_total(), 0);
    a.set(Doc(0), &url(), &[0; 20], &[]).unwrap();
    a.set(Doc(1), &url(), &[0; 10], &[]).unwrap();
    a.set(Doc(3), &url(), &[0; 20], &[]).unwrap();
}

#[test]
fn a_document_that_never_drains_keeps_at_most_twice_the_quota() {
    let quota = 1_000;
    let mut a = area_with(Limits {
        quota,
        ..Limits::default()
    });
    for i in 0..1_000u16 {
        a.set(D1, &url(), &u("k"), &vec![i; quota - 1]).unwrap();
    }
    let drained = a.drain(D2).unwrap();
    let held: usize = drained
        .events
        .iter()
        .map(|e| {
            [&e.key, &e.old, &e.new]
                .iter()
                .map(|u| u.as_ref().map_or(0, |u| u.len()))
                .sum::<usize>()
        })
        .sum();
    assert!(held <= 2 * quota, "{held} units");
    // Each event holds the key, the old value and the new: one fits.
    assert_eq!(drained.events.len(), 1);
    assert_eq!(drained.missed, 999);
    assert_eq!(
        drained.events[0].new.as_ref().unwrap()[0],
        999,
        "the newest is kept"
    );
}

#[test]
fn small_events_fill_the_queue_up_to_the_units_cap() {
    let mut a = area_with(Limits {
        quota: 100,
        max_queued: 1_000,
        ..Limits::default()
    });
    for i in 0..300u16 {
        a.set(D1, &url(), &[1], &[i]).unwrap();
    }
    // Each event after the first holds 3 units, so the queue stops within
    // one event of 200, far below the count cap.
    let d = a.drain(D2).unwrap();
    let held: usize = d.events.len() * 3;
    assert!((198..=200).contains(&held), "{held}");
    assert_eq!(d.events.len() as u64 + d.missed, 300);
    assert_eq!(d.events.back().unwrap().new.as_deref(), Some(&[299][..]));
}

#[test]
fn the_units_count_starts_over_wherever_the_queue_does() {
    let quota = 100;
    let limits = Limits {
        quota,
        ..Limits::default()
    };
    let fill = |a: &mut Area<Key>| {
        for i in 0..4u16 {
            a.set(D1, &url(), &u("k"), &vec![i; quota - 1]).unwrap();
        }
    };
    let two_small = |a: &mut Area<Key>| {
        a.set(D1, &url(), &[1], &[1]).unwrap();
        a.set(D1, &url(), &[2], &[2]).unwrap();
    };
    // After a drain.
    let mut a = area_with(limits);
    fill(&mut a);
    a.drain(D2).unwrap();
    a.clear(D1, &url()).unwrap();
    a.drain(D2).unwrap();
    two_small(&mut a);
    assert_eq!(a.drain(D2).unwrap().events.len(), 2);
    // After clear-site-data.
    let mut a = area_with(limits);
    fill(&mut a);
    a.clear_site_data(|k| *k == A);
    two_small(&mut a);
    assert_eq!(a.drain(D2).unwrap().events.len(), 2);
    // After a move away and back.
    let mut a = area_with(limits);
    fill(&mut a);
    a.attach(D2, B).unwrap();
    a.attach(D2, A).unwrap();
    a.clear(D1, &url()).unwrap();
    a.drain(D2).unwrap();
    two_small(&mut a);
    assert_eq!(a.drain(D2).unwrap().events.len(), 2);
}
