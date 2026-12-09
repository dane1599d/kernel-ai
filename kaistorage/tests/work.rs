//! Memory, counted per thread by testkit's allocator: reads cost nothing, a
//! write costs its own units, an event to many documents shares them, and a
//! blob is never trusted for a size before its bytes are there.

mod common;
#[path = "../../testkit/hostile.rs"]
mod hostile;

use common::*;
use kaistorage::{Area, Doc, Error, Limits};

const MIB: usize = 1 << 20;

/// An area whose partition A holds every one-unit key, each with an empty
/// value, so it is at the entry cap.
fn full() -> Area<Key> {
    let mut a = area();
    for unit in 0..=u16::MAX {
        a.set(D1, &url(), &[unit], &[]).unwrap();
    }
    a
}

#[test]
fn reads_and_a_walk_of_every_key_allocate_nothing() {
    let a = full();
    let (seen, peak) = hostile::peak_alloc(|| {
        let mut seen = 0;
        for n in 0..a.length(D2).unwrap() {
            let key = a.key(D2, n).unwrap().unwrap();
            seen += usize::from(a.get(D2, key).unwrap().is_some());
        }
        for n in (0..a.length(D2).unwrap()).rev() {
            seen += usize::from(a.key(D2, n).unwrap().is_some());
        }
        seen
    });
    assert_eq!(seen, 2 << 16);
    assert_eq!(peak, 0);
}

#[test]
fn a_write_costs_its_units_once_however_many_documents_hear_it() {
    let mut a = area();
    for d in 10..1_010 {
        a.attach(Doc(d), A).unwrap();
    }
    let value = vec![b'v' as u16; MIB / 2];
    let ((), peak) = hostile::peak_alloc(|| a.set(D1, &url(), &u("k"), &value).unwrap());
    // The value once (1 MiB), the key, a map node, and for each of the 1,001
    // other documents a first queue of four events of four slice pointers,
    // four order numbers, and its place in the index of queue fronts.
    assert!(
        peak < MIB + 1_001 * (4 * (64 + 8) + 64) + 4096,
        "{peak} bytes"
    );
    assert_eq!(a.drain(Doc(500)).unwrap().events.len(), 1);
}

#[test]
fn a_refused_write_copies_nothing() {
    let mut a = area();
    a.set(D1, &url(), &u("k"), &u("v")).unwrap();
    let over = vec![1u16; Limits::default().quota + 1];
    for (key, value) in [
        (&over[..], &[][..]),
        (&[2], &over[..]),
        (&u("k")[..], &over[..]),
    ] {
        let (r, peak) = hostile::peak_alloc(|| a.set(D1, &url(), key, value));
        assert_eq!(r, Err(Error::QuotaExceeded));
        assert_eq!(peak, 0);
    }
    // A partition the refused write would have started is not left behind.
    let (r, peak) = hostile::peak_alloc(|| a.set(D3, &url(), &over, &[]));
    assert_eq!(r, Err(Error::QuotaExceeded));
    assert_eq!(peak, 0);
    assert_eq!(a.export(&B), area().export(&B));
}

#[test]
fn a_flood_holds_at_most_the_queue_cap_of_events() {
    let mut a = area();
    let ((), peak) = hostile::peak_alloc(|| {
        for i in 0..100_000u32 {
            a.set(D1, &url(), &u("key"), &u(&format!("{i:08}")))
                .unwrap();
        }
    });
    // Each queued event keeps its old and new values (8 units and a count
    // each) alive; the queue holds 1,024 of them.
    let per_event = 3 * 16 + 2 * (16 + 16);
    let cap = Limits::default().max_queued;
    assert!(peak < cap * per_event * 2 + (64 << 10), "{peak} bytes");
}

#[test]
fn copy_shares_keys_and_values() {
    let mut a = area();
    let value = vec![1u16; MIB];
    a.set(D1, &url(), &u("a"), &value).unwrap();
    a.set(D1, &url(), &u("b"), &value).unwrap();
    let (r, peak) = hostile::peak_alloc(|| a.copy(&A, B));
    r.unwrap();
    assert!(peak < 4096, "{peak} bytes");
    assert_eq!(a.used(&B), 2 + 2 * MIB);
}

#[test]
fn export_and_restore_cost_about_the_blob() {
    let a = full();
    let (bytes, peak) = hostile::peak_alloc(|| a.export(&A));
    assert_eq!(bytes.len(), 10 + (1 << 16) * 10 + 4);
    assert_eq!(peak, bytes.len(), "sized once, never grown");
    let mut b: Area<Key> = Area::new(Limits::default());
    let (r, peak) = hostile::peak_alloc(|| b.restore(B, &bytes));
    r.unwrap();
    // Per entry: two shared slices with their counts, and the map's share of
    // a node.
    assert!(peak < (1 << 16) * 160, "{peak} bytes");
}

#[test]
fn claimed_counts_and_lengths_are_never_allocated() {
    let mut a = area();
    let claims = [
        sign([&b"KSTO\x01\x00"[..], &65_536u32.to_le_bytes()].concat()),
        sign(
            [
                &b"KSTO\x01\x00\x01\x00\x00\x00"[..],
                &u32::MAX.to_le_bytes(),
            ]
            .concat(),
        ),
        sign(
            [
                &b"KSTO\x01\x00\x01\x00\x00\x00"[..],
                &(1u32 << 30).to_le_bytes(),
                b"ab",
            ]
            .concat(),
        ),
        sign(
            [
                &b"KSTO\x01\x00\x01\x00\x00\x00\x01\x00\x00\x00k\x00"[..],
                &u32::MAX.to_le_bytes(),
            ]
            .concat(),
        ),
    ];
    for bytes in claims {
        let (r, peak) = hostile::peak_alloc(|| a.restore(A, &bytes));
        assert!(r.is_err());
        assert!(peak < 256, "{peak} bytes for {r:?}");
    }
}

#[test]
fn a_document_that_never_drains_pins_no_more_than_twice_the_quota() {
    let quota = 1 << 20;
    let mut a = area_with(Limits {
        quota,
        ..Limits::default()
    });
    let values = [vec![1u16; quota - 1], vec![2u16; quota - 1]];
    let ((), peak) = hostile::peak_alloc(|| {
        for i in 0..200 {
            a.set(D1, &url(), &[0], &values[i % 2]).unwrap();
        }
    });
    // The partition's value, the queue's old and new ones (up to twice the
    // quota), and the next value being copied: four values of 2 MiB, not
    // the two hundred a count cap alone would keep.
    assert!(peak < 4 * 2 * quota + (64 << 10), "{peak} bytes");
    assert_eq!(a.drain(D2).unwrap().missed, 199);
}

#[test]
fn long_distinct_urls_are_held_to_the_queue_cap() {
    let mut a = area();
    let ((), peak) = hostile::peak_alloc(|| {
        for i in 0..64 {
            // 2 MiB URLs, each its own, as after pushStates.
            let tag: std::sync::Arc<str> =
                format!("https://example.com/{i}{}", "p".repeat(2 * MIB)).into();
            a.set(D1, &tag, &u("k"), &[i]).unwrap();
        }
    });
    // A queue takes 10 Mi units and 8 Ki: five of them, not sixty-four. The
    // test's own String and its copy into the Arc are two more.
    assert!(peak < 7 * 2 * MIB + (64 << 10), "{peak} bytes");
    assert_eq!(a.drain(D2).unwrap().events.len(), 5);
}

#[test]
fn writing_clearing_and_moving_on_pins_no_more_than_the_shared_cap() {
    // A writer and a watcher on 256 partitions of 256 sites: the writer
    // replaces a near-quota value, clears, and moves on, so each partition's
    // budget comes back while its watcher keeps the events.
    let quota = 1 << 16;
    let limits = Limits {
        quota,
        max_queued_units: 1 << 20,
        ..Limits::default()
    };
    let mut a: Area<(u32, u32)> = Area::new(limits);
    let tag: std::sync::Arc<str> = "u".into();
    let ((), peak) = hostile::peak_alloc(|| {
        for p in 0..256u32 {
            let (writer, watcher) = (Doc(2 * u64::from(p)), Doc(2 * u64::from(p) + 1));
            a.attach(writer, (p, 0)).unwrap();
            a.attach(watcher, (p, 0)).unwrap();
            a.set(writer, &tag, &[0], &vec![1; quota - 1]).unwrap();
            a.set(writer, &tag, &[0], &vec![2; quota - 1]).unwrap();
            a.clear(writer, &tag).unwrap();
            a.detach(writer);
        }
    });
    assert_eq!(a.used_total(), 0);
    assert!(a.queued_units() <= 1 << 20);
    // The shared 1 Mi units (2 MiB) and the documents' bookkeeping, not 256
    // pairs of 128 KiB values (64 MiB).
    assert!(peak < 3 * MIB, "{peak} bytes");
}
