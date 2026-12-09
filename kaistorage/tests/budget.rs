//! Budgets beyond one partition: each site's partitions and code units, the
//! area's memory bound, and the code units a document's event queue keeps
//! alive.

mod common;
#[path = "../../testkit/hostile.rs"]
mod hostile;

use common::*;
use kaistorage::{Area, Doc, Error, Event, Limits};
use std::sync::Arc;

/// What a document's queue takes beyond twice the quota, for URLs.
const ALLOWANCE: usize = 8 << 10;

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

/// What an event keeps alive, as the crate counts it.
fn units(e: &Event) -> usize {
    let len = |u: &Option<Arc<[u16]>>| u.as_ref().map_or(0, |u| u.len());
    len(&e.key) + len(&e.old) + len(&e.new) + e.url.len()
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
        max_queued: 5,
        max_queued_units: 120,
        ..Limits::default()
    };
    let mut a = sites(limits);
    let mut rng = hostile::XorShift::new(0x5173);
    for step in 0..50_000 {
        // Each write's own URL, so a drained copy shows which write it is.
        let tag: Arc<str> = format!("u{step}").into();
        // Eight documents, five attached to start with.
        let doc = Doc(rng.below(8) as u64);
        let i = rng.below(ALL.len());
        let key = [rng.below(4) as u16];
        let value = vec![7u16; rng.below(12)];
        match rng.below(16) {
            0 => drop(a.clear(doc, &tag)),
            1 => drop(a.copy(&ALL[i], ALL[rng.below(ALL.len())])),
            2 => drop(a.clear_site_data(|k| k.0 == ALL[i].0)),
            3 => {
                let blob = a.export(&ALL[rng.below(ALL.len())]);
                let _ = a.restore(ALL[i], &blob);
            }
            4 => drop(a.attach(doc, ALL[i])),
            5 => drop(a.detach(doc)),
            6 => drop(a.drain(doc)),
            7 => drop(a.end_session(|k| *k == ALL[i])),
            8 | 9 => drop(a.remove(doc, &tag, &key)),
            _ => drop(a.set(doc, &tag, &key, &value)),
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
        assert!(a.queued_units() <= limits.max_queued_units);
        // Now and then, every queue against the area's total.
        if step % 97 == 0 {
            let before = a.queued_units();
            // Each write counts once, however many queues hold a copy.
            let mut writes = std::collections::BTreeMap::new();
            for d in 0..8 {
                if let Ok(q) = a.drain(Doc(d)) {
                    let own: usize = q.events.iter().map(units).sum();
                    assert!(q.events.len() <= limits.max_queued);
                    assert!(own <= 2 * limits.quota + ALLOWANCE);
                    for e in &q.events {
                        writes.insert(Arc::as_ptr(&e.url) as *const u8 as usize, units(e));
                    }
                }
            }
            assert_eq!(writes.values().sum::<usize>(), before);
            assert_eq!(a.queued_units(), 0);
        }
    }
    // Emptied, every budget is whole again.
    a.clear_site_data(|_| true);
    assert_eq!(a.used_total(), 0);
    for (d, k) in ALL.iter().enumerate() {
        a.attach(Doc(d as u64), *k).unwrap();
    }
    a.set(Doc(0), &url(), &[0; 20], &[]).unwrap();
    a.set(Doc(1), &url(), &[0; 10], &[]).unwrap();
    a.set(Doc(3), &url(), &[0; 20], &[]).unwrap();
}

#[test]
fn urls_count_toward_the_queue() {
    let quota = 1_000;
    let mut a = area_with(Limits {
        quota,
        ..Limits::default()
    });
    // Each write is small, but tagged with its own 6,000-byte URL, as after a
    // pushState of a long URL: one such event fits twice the quota and 8 Ki.
    for i in 0..100u16 {
        let tag: Arc<str> = format!("https://example.com/{i:04}{}", "p".repeat(5_976)).into();
        a.set(D1, &tag, &[1], &[i]).unwrap();
    }
    let d = a.drain(D2).unwrap();
    assert_eq!((d.events.len(), d.missed), (1, 99));
    assert!(d.events[0].url.starts_with("https://example.com/0099"));
    // An event over the cap on its own is missed, and what was queued stays.
    a.set(D1, &url(), &[1], &[1]).unwrap();
    let huge: Arc<str> = "h".repeat(2 * quota + ALLOWANCE).into();
    a.set(D1, &huge, &[1], &[2]).unwrap();
    let d = a.drain(D2).unwrap();
    assert_eq!((d.events.len(), d.missed), (1, 1));
    assert_eq!(d.events[0].url, url());
}

#[test]
fn queued_events_of_every_document_share_one_cap() {
    let limits = Limits {
        quota: 100,
        max_queued_units: 300,
        ..Limits::default()
    };
    let mut a: Area<(u32, u32)> = Area::new(limits);
    let tag: Arc<str> = "u".into();
    // A writer and a watcher on each of four partitions of four sites. A set
    // holds 1 + 99 + 1 units and a clear 1, so about two of each pair fit
    // the shared 300.
    for p in 0..4u32 {
        let (writer, watcher) = (Doc(2 * u64::from(p)), Doc(2 * u64::from(p) + 1));
        a.attach(writer, (p, 0)).unwrap();
        a.attach(watcher, (p, 0)).unwrap();
        a.set(writer, &tag, &[1], &[p as u16; 99]).unwrap();
        // The clear gives the site budget back; the events stay queued until
        // the shared cap takes them.
        a.clear(writer, &tag).unwrap();
        assert!(a.queued_units() <= 300);
    }
    let got: Vec<_> = (0..4u64)
        .map(|p| {
            let d = a.drain(Doc(2 * p + 1)).unwrap();
            (d.events.len(), d.missed)
        })
        .collect();
    // The oldest go first, whichever document holds them.
    assert_eq!(got, [(0, 2), (1, 1), (2, 0), (2, 0)]);
    assert_eq!(a.queued_units(), 0);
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
    let held: usize = drained.events.iter().map(units).sum();
    assert!(held <= 2 * quota + ALLOWANCE, "{held} units");
    // Each event holds the key, the old value, the new one and the URL, 2,023
    // units: five fit.
    assert_eq!(drained.events.len(), 5);
    assert_eq!(drained.missed, 995);
    let newest = drained.events.back().unwrap();
    assert_eq!(newest.new.as_ref().unwrap()[0], 999, "the newest is kept");
}

#[test]
fn a_write_heard_by_many_documents_counts_once_toward_the_shared_cap() {
    let limits = Limits {
        quota: 6_000,
        max_queued_units: 2_500,
        ..Limits::default()
    };
    let mut a = area_with(limits);
    for d in 10..1_010 {
        a.attach(Doc(d), A).unwrap();
    }
    let tag: Arc<str> = "u".into();
    // Each write's event holds 1 + 999 + 1 units.
    a.set(D1, &tag, &[1], &[7; 999]).unwrap();
    a.set(D1, &tag, &[2], &[8; 999]).unwrap();
    // 1,001 copies of two writes, shared: 2,002 units, not two million.
    assert_eq!(a.queued_units(), 2 * 1_001);
    assert_eq!(a.drain(Doc(500)).unwrap().events.len(), 2);
    // Draining one copy releases nothing; the last copy releases the write.
    assert_eq!(a.queued_units(), 2 * 1_001);
    for d in (10..1_010).filter(|d| *d != 500).chain([2]) {
        a.drain(Doc(d)).unwrap();
    }
    assert_eq!(a.queued_units(), 0);
    // A third write past the shared 2,500 drops the oldest from every queue.
    for k in 3..6 {
        a.set(D1, &tag, &[k], &[9; 999]).unwrap();
    }
    assert_eq!(a.queued_units(), 2 * 1_001);
    for d in [Doc(10), Doc(777), D2] {
        let q = a.drain(d).unwrap();
        assert_eq!((q.events.len(), q.missed), (2, 1));
        assert_eq!(q.events[0].key.as_deref(), Some(&[4][..]));
    }
}

#[test]
fn small_events_fill_the_queue_up_to_the_units_cap() {
    let limits = Limits {
        quota: 100,
        max_queued: 10_000,
        ..Limits::default()
    };
    let mut a = area_with(limits);
    let tag: Arc<str> = "u".into();
    for i in 0..6_000u16 {
        a.set(D1, &tag, &[1], &[i]).unwrap();
    }
    // Each event after the first holds 4 units, so the queue stops within one
    // event of its cap, far below the count cap.
    let d = a.drain(D2).unwrap();
    let held: usize = d.events.iter().map(units).sum();
    let cap = 2 * 100 + ALLOWANCE;
    assert!((cap - 3..=cap).contains(&held), "{held}");
    assert_eq!(d.events.len() as u64 + d.missed, 6_000);
    assert_eq!(d.events.back().unwrap().new.as_deref(), Some(&[5_999][..]));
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
