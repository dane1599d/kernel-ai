//! The Storage interface's operations, its quota, and its events, as the HTML
//! standard's "Web storage" section gives them.

mod common;

use common::*;
use kaistorage::{Area, Doc, Drained, Error, Event, Limits};
use std::sync::Arc;

fn arc(s: &str) -> Option<Arc<[u16]>> {
    Some(u(s).into())
}

fn ev(key: Option<&str>, old: Option<&str>, new: Option<&str>) -> Event {
    Event {
        key: key.and_then(arc),
        old: old.and_then(arc),
        new: new.and_then(arc),
        url: url(),
    }
}

fn events(area: &mut Area<Key>, doc: Doc) -> Vec<Event> {
    area.drain(doc).unwrap().events.into()
}

#[test]
fn get_set_remove_clear_key_and_length() {
    let mut a = area();
    assert_eq!(a.get(D1, &u("k")), Ok(None));
    assert_eq!(a.length(D1), Ok(0));
    a.set(D1, &url(), &u("b"), &u("2")).unwrap();
    a.set(D1, &url(), &u("a"), &u("1")).unwrap();
    a.set(D1, &url(), &u("c"), &u("")).unwrap();
    assert_eq!(a.get(D2, &u("a")), Ok(Some(&u("1")[..])));
    assert_eq!(a.get(D1, &u("c")), Ok(Some(&[][..])));
    assert_eq!(a.length(D1), Ok(3));
    let keys: Vec<_> = (0..3)
        .map(|n| a.key(D1, n).unwrap().unwrap().to_vec())
        .collect();
    assert_eq!(keys, [u("a"), u("b"), u("c")]);
    a.set(D1, &url(), &u("a"), &u("one")).unwrap();
    assert_eq!(a.get(D1, &u("a")), Ok(Some(&u("one")[..])));
    assert_eq!(a.used(&A), 1 + 3 + 1 + 1 + 1);
    a.remove(D1, &url(), &u("b")).unwrap();
    assert_eq!(a.length(D1), Ok(2));
    assert_eq!(a.get(D1, &u("b")), Ok(None));
    a.clear(D2, &url()).unwrap();
    assert_eq!(a.length(D1), Ok(0));
    assert_eq!(a.used(&A), 0);
}

#[test]
fn partitions_are_apart() {
    let mut a = area();
    a.set(D1, &url(), &u("k"), &u("from A")).unwrap();
    a.set(D3, &url(), &u("k"), &u("from B")).unwrap();
    assert_eq!(a.get(D2, &u("k")), Ok(Some(&u("from A")[..])));
    assert_eq!(a.get(D3, &u("k")), Ok(Some(&u("from B")[..])));
    a.clear(D3, &url()).unwrap();
    assert_eq!(a.get(D1, &u("k")), Ok(Some(&u("from A")[..])));
}

#[test]
fn a_document_not_attached_is_refused() {
    let mut a = area();
    let stray = Doc(99);
    assert_eq!(a.get(stray, &u("k")), Err(Error::NoDocument));
    assert_eq!(
        a.set(stray, &url(), &u("k"), &u("v")),
        Err(Error::NoDocument)
    );
    assert_eq!(a.remove(stray, &url(), &u("k")), Err(Error::NoDocument));
    assert_eq!(a.clear(stray, &url()), Err(Error::NoDocument));
    assert_eq!(a.drain(stray), Err(Error::NoDocument));
    assert!(a.detach(D1));
    assert_eq!(a.length(D1), Err(Error::NoDocument));
    assert!(!a.detach(D1));
}

#[test]
fn events_reach_the_other_documents_of_the_partition_never_the_writer() {
    let mut a = area();
    let d4 = Doc(4);
    a.attach(d4, A).unwrap();
    a.set(D1, &url(), &u("k"), &u("v")).unwrap();
    a.set(D2, &url(), &u("k"), &u("w")).unwrap();
    a.remove(D1, &url(), &u("k")).unwrap();
    a.set(D1, &url(), &u("j"), &u("x")).unwrap();
    a.clear(D1, &url()).unwrap();
    assert_eq!(
        events(&mut a, D2),
        [
            ev(Some("k"), None, Some("v")),
            ev(Some("k"), Some("w"), None),
            ev(Some("j"), None, Some("x")),
            ev(None, None, None),
        ]
    );
    assert_eq!(
        events(&mut a, D1),
        [ev(Some("k"), Some("v"), Some("w"))],
        "D1 sees only D2's write"
    );
    assert_eq!(events(&mut a, d4).len(), 5);
    assert_eq!(events(&mut a, D3), [], "B's document hears nothing from A");
    assert_eq!(events(&mut a, D2), [], "drained");
}

#[test]
fn writes_that_change_nothing_send_nothing() {
    let mut a = area();
    a.set(D1, &url(), &u("k"), &u("v")).unwrap();
    events(&mut a, D2);
    a.set(D1, &url(), &u("k"), &u("v")).unwrap();
    a.remove(D1, &url(), &u("absent")).unwrap();
    a.clear(D3, &url()).unwrap();
    a.remove(D3, &url(), &u("k")).unwrap();
    assert_eq!(events(&mut a, D2), []);
    a.set(D1, &url(), &u("k"), &u("w")).unwrap();
    a.remove(D1, &url(), &u("k")).unwrap();
    assert_eq!(
        events(&mut a, D2),
        [
            ev(Some("k"), Some("v"), Some("w")),
            ev(Some("k"), Some("w"), None)
        ]
    );
    a.clear(D1, &url()).unwrap();
    assert_eq!(events(&mut a, D2), []);
}

#[test]
fn moving_a_document_drops_what_was_queued_for_it() {
    let mut a = area();
    a.set(D1, &url(), &u("k"), &u("v")).unwrap();
    a.attach(D2, B).unwrap();
    assert_eq!(events(&mut a, D2), []);
    assert_eq!(a.get(D2, &u("k")), Ok(None));
    a.set(D3, &url(), &u("k"), &u("b")).unwrap();
    assert_eq!(events(&mut a, D2), [ev(Some("k"), None, Some("b"))]);
    a.set(D1, &url(), &u("k"), &u("w")).unwrap();
    assert_eq!(events(&mut a, D2), []);
}

#[test]
fn the_quota_counts_code_units_of_keys_and_values() {
    let mut a = area_with(Limits {
        quota: 10,
        ..Limits::default()
    });
    a.set(D1, &url(), &u("ab"), &u("cdef")).unwrap();
    // "é" is one unit, "😀" two.
    a.set(D1, &url(), &u("é"), &u("😀")).unwrap();
    assert_eq!(a.used(&A), 9);
    assert_eq!(
        a.set(D1, &url(), &u("x"), &u("y")),
        Err(Error::QuotaExceeded)
    );
    a.set(D1, &url(), &u("x"), &u("")).unwrap();
    assert_eq!(a.used(&A), 10);
    // Each partition has its own quota.
    a.set(D3, &url(), &u("0123"), &u("456789")).unwrap();
}

#[test]
fn a_write_that_crosses_the_quota_keeps_the_old_value_and_sends_nothing() {
    let mut a = area_with(Limits {
        quota: 8,
        ..Limits::default()
    });
    a.set(D1, &url(), &u("k"), &u("old")).unwrap();
    events(&mut a, D2);
    assert_eq!(
        a.set(D1, &url(), &u("k"), &u("12345678")),
        Err(Error::QuotaExceeded)
    );
    assert_eq!(a.get(D1, &u("k")), Ok(Some(&u("old")[..])));
    assert_eq!(a.used(&A), 4);
    assert_eq!(events(&mut a, D2), []);
    // The old value's units are given back first: a value as large as the
    // quota allows replaces it.
    a.set(D1, &url(), &u("k"), &u("1234567")).unwrap();
    assert_eq!(a.used(&A), 8);
    a.set(D1, &url(), &u("k"), &u("")).unwrap();
    assert_eq!(a.used(&A), 1);
}

#[test]
fn the_entry_cap_refuses_new_keys_but_not_new_values() {
    let mut a = area_with(Limits {
        max_entries: 2,
        ..Limits::default()
    });
    a.set(D1, &url(), &u("a"), &u("1")).unwrap();
    a.set(D1, &url(), &u("b"), &u("2")).unwrap();
    assert_eq!(
        a.set(D1, &url(), &u("c"), &u("3")),
        Err(Error::QuotaExceeded)
    );
    a.set(D1, &url(), &u("a"), &u("9")).unwrap();
    a.remove(D1, &url(), &u("b")).unwrap();
    a.set(D1, &url(), &u("c"), &u("3")).unwrap();
}

#[test]
fn the_partition_cap_refuses_a_new_partition_only() {
    let mut a = area_with(Limits {
        max_partitions: 1,
        ..Limits::default()
    });
    a.set(D1, &url(), &u("a"), &u("1")).unwrap();
    assert_eq!(
        a.set(D3, &url(), &u("a"), &u("1")),
        Err(Error::QuotaExceeded)
    );
    assert_eq!(a.length(D3), Ok(0));
    a.set(D2, &url(), &u("b"), &u("2")).unwrap();
    // An emptied partition no longer counts.
    a.clear(D1, &url()).unwrap();
    a.set(D3, &url(), &u("a"), &u("1")).unwrap();
}

#[test]
fn the_document_cap() {
    let mut a = area_with(Limits {
        max_documents: 3,
        ..Limits::default()
    });
    assert_eq!(a.attach(Doc(4), A), Err(Error::TooManyDocuments));
    // Moving one already attached is no new document.
    a.attach(D1, B).unwrap();
    a.detach(D2);
    a.attach(Doc(4), A).unwrap();
}

#[test]
fn a_full_queue_drops_the_oldest_and_counts_them() {
    let mut a = area_with(Limits {
        max_queued: 2,
        ..Limits::default()
    });
    for v in ["1", "2", "3", "4", "5"] {
        a.set(D1, &url(), &u("k"), &u(v)).unwrap();
    }
    let Drained { events, missed } = a.drain(D2).unwrap();
    assert_eq!(missed, 3);
    assert_eq!(
        Vec::from(events),
        [
            ev(Some("k"), Some("3"), Some("4")),
            ev(Some("k"), Some("4"), Some("5"))
        ]
    );
    assert_eq!(a.drain(D2).unwrap(), Drained::default());
    let mut none = area_with(Limits {
        max_queued: 0,
        ..Limits::default()
    });
    none.set(D1, &url(), &u("k"), &u("v")).unwrap();
    assert_eq!(
        none.drain(D2).unwrap(),
        Drained {
            events: [].into(),
            missed: 1
        }
    );
}

#[test]
fn clear_site_data_drops_partitions_and_their_queued_events() {
    let mut a = area();
    a.set(D1, &url(), &u("secret"), &u("v")).unwrap();
    a.set(D3, &url(), &u("k"), &u("b")).unwrap();
    assert_eq!(a.clear_site_data(|k| k.0 == "example.com"), 1);
    assert_eq!(a.length(D1), Ok(0));
    assert_eq!(
        events(&mut a, D2),
        [],
        "the event carried the cleared value"
    );
    assert_eq!(a.get(D3, &u("k")), Ok(Some(&u("b")[..])));
    assert_eq!(a.clear_site_data(|_| false), 0);
    // The documents stay attached.
    a.set(D1, &url(), &u("k"), &u("v")).unwrap();
}

#[test]
fn session_end_drops_partitions_and_detaches_their_documents() {
    let mut a = area();
    a.set(D1, &url(), &u("k"), &u("v")).unwrap();
    a.set(D3, &url(), &u("k"), &u("b")).unwrap();
    assert_eq!(a.end_session(|k| *k == A), 1);
    assert_eq!(a.length(D1), Err(Error::NoDocument));
    assert_eq!(a.length(D2), Err(Error::NoDocument));
    assert_eq!(a.length(D3), Ok(1));
    a.attach(D1, A).unwrap();
    assert_eq!(a.length(D1), Ok(0));
}

#[test]
fn copy_starts_a_new_session_partition_from_an_old_one() {
    let mut a = area();
    a.set(D1, &url(), &u("k"), &u("v")).unwrap();
    a.set(D3, &url(), &u("old"), &u("gone")).unwrap();
    a.copy(&A, B).unwrap();
    assert_eq!(a.get(D3, &u("k")), Ok(Some(&u("v")[..])));
    assert_eq!(a.get(D3, &u("old")), Ok(None));
    assert_eq!(events(&mut a, D3), [], "a copy sends no event");
    // The two go their own ways from here.
    a.set(D3, &url(), &u("k"), &u("w")).unwrap();
    assert_eq!(a.get(D1, &u("k")), Ok(Some(&u("v")[..])));
    // Copying an empty partition empties the target.
    a.clear(D1, &url()).unwrap();
    a.copy(&A, B).unwrap();
    assert_eq!(a.length(D3), Ok(0));
    let mut capped = area_with(Limits {
        max_partitions: 1,
        ..Limits::default()
    });
    capped.set(D1, &url(), &u("k"), &u("v")).unwrap();
    assert_eq!(capped.copy(&A, B), Err(Error::QuotaExceeded));
    capped.copy(&A, A).unwrap();
}

#[test]
fn key_n_keeps_its_order_while_the_key_set_is_unchanged() {
    let mut a = area();
    for k in ["d", "b", "e", "a", "c"] {
        a.set(D1, &url(), &u(k), &u("v")).unwrap();
    }
    let walk = |a: &Area<Key>, order: &mut dyn Iterator<Item = usize>| -> Vec<Vec<u16>> {
        order
            .map(|n| a.key(D1, n).unwrap().unwrap().to_vec())
            .collect()
    };
    let up = walk(&a, &mut (0..5));
    assert_eq!(up, ["a", "b", "c", "d", "e"].map(u));
    let mut down = walk(&a, &mut (0..5).rev());
    down.reverse();
    assert_eq!(down, up);
    assert_eq!(
        walk(&a, &mut [3, 1, 4, 0, 2].into_iter()),
        ["d", "b", "e", "a", "c"].map(u)
    );
    // A value change keeps the walk where it is.
    assert_eq!(a.key(D1, 2), Ok(Some(&u("c")[..])));
    a.set(D1, &url(), &u("c"), &u("w")).unwrap();
    assert_eq!(a.key(D1, 3), Ok(Some(&u("d")[..])));
    // A new key or a removed one moves the keys after it.
    a.set(D1, &url(), &u("bb"), &u("v")).unwrap();
    assert_eq!(a.key(D1, 3), Ok(Some(&u("c")[..])));
    a.remove(D1, &url(), &u("a")).unwrap();
    assert_eq!(a.key(D1, 3), Ok(Some(&u("d")[..])));
    assert_eq!(a.key(D1, 2), Ok(Some(&u("c")[..])));
}

#[test]
fn events_carry_the_url_the_writer_tagged() {
    let mut a = area();
    a.attach(Doc(4), A).unwrap();
    let page: Arc<str> = Arc::from("https://example.com/cart?id=1");
    let other: Arc<str> = Arc::from("https://example.com/after-pushstate");
    a.set(D1, &page, &u("k"), &u("v")).unwrap();
    a.remove(D2, &other, &u("k")).unwrap();
    a.set(D1, &page, &u("k"), &u("v")).unwrap();
    a.clear(D1, &other).unwrap();
    let urls: Vec<_> = a
        .drain(Doc(4))
        .unwrap()
        .events
        .iter()
        .map(|e| e.url.clone())
        .collect();
    assert_eq!(urls, [page.clone(), other.clone(), page, other]);
}

#[test]
fn clear_site_data_of_a_third_party_origin() {
    // Keys of top-level site and origin: ads.example framed under two sites,
    // and news.example's own storage.
    type K = (&'static str, &'static str);
    let own: K = ("news.example", "https://news.example");
    let ads_in_news: K = ("news.example", "https://ads.example");
    let ads_in_shop: K = ("shop.example", "https://ads.example");
    let keys = [own, ads_in_news, ads_in_shop];
    let fill = || {
        let mut a: Area<K> = Area::new(Limits::default());
        for (i, k) in keys.iter().enumerate() {
            a.attach(Doc(i as u64), *k).unwrap();
            a.set(Doc(i as u64), &url(), &u("k"), &u("v")).unwrap();
        }
        a
    };
    // The header, sent by ads.example on a response fetched under
    // news.example: that one partition.
    let mut a = fill();
    assert_eq!(
        a.clear_site_data(|k| *k == ("news.example", "https://ads.example")),
        1
    );
    assert_eq!(keys.map(|k| a.used(&k) > 0), [true, false, true]);
    // The user clearing ads.example: everywhere it is the origin's site.
    let mut a = fill();
    let site = |origin: &str| origin.trim_start_matches("https://").to_owned();
    assert_eq!(
        a.clear_site_data(|k| k.0 == "ads.example" || site(k.1) == "ads.example"),
        2
    );
    assert_eq!(keys.map(|k| a.used(&k) > 0), [true, false, false]);
    // The user clearing news.example: its own storage and what it framed.
    let mut a = fill();
    assert_eq!(
        a.clear_site_data(|k| k.0 == "news.example" || site(k.1) == "news.example"),
        2
    );
    assert_eq!(keys.map(|k| a.used(&k) > 0), [false, false, true]);
}

#[test]
fn attaching_again_to_the_same_partition_keeps_the_queue() {
    let mut a = area();
    a.set(D1, &url(), &u("k"), &u("v")).unwrap();
    a.attach(D2, A).unwrap();
    assert_eq!(events(&mut a, D2), [ev(Some("k"), None, Some("v"))]);
    // The cap counts against a new document only.
    let mut full = area_with(Limits {
        max_documents: 3,
        ..Limits::default()
    });
    full.attach(D1, A).unwrap();
}
