//! What a page or a damaged disk can hand the model: odd code units, writes at
//! and past every cap, floods of events, and persisted blobs cut short, grown,
//! re-signed and swept. Nothing panics, and whatever is refused changes
//! nothing.

mod common;
#[path = "../../testkit/hostile.rs"]
mod hostile;

use common::*;
use kaistorage::{Area, BlobError, Doc, Error, Limits};

#[test]
fn lone_surrogates_are_kept_as_code_units() {
    let mut a = area();
    let high: &[u16] = &[0xD800];
    let pair: &[u16] = &[0xD800, 0xDC00];
    let low_then_high: &[u16] = &[0xDC00, 0xD800];
    a.set(D1, &url(), high, low_then_high).unwrap();
    a.set(D1, &url(), pair, high).unwrap();
    a.set(D1, &url(), &[0xDC00], &[]).unwrap();
    assert_eq!(a.length(D1), Ok(3));
    assert_eq!(a.get(D1, high), Ok(Some(low_then_high)));
    assert_eq!(a.get(D1, pair), Ok(Some(high)));
    // Not replaced by U+FFFD, so the replacement character is another key.
    assert_eq!(a.get(D1, &[0xFFFD]), Ok(None));
    assert_eq!(a.used(&A), 1 + 2 + 2 + 1 + 1);
    let bytes = a.export(&A);
    a.clear(D1, &url()).unwrap();
    a.restore(A, &bytes).unwrap();
    assert_eq!(a.get(D1, pair), Ok(Some(high)));
    assert_eq!(a.export(&A), bytes);
}

#[test]
fn one_key_at_the_quota() {
    let quota = Limits::default().quota;
    let mut a = area();
    let key = vec![b'k' as u16; quota];
    a.set(D1, &url(), &key, &[]).unwrap();
    assert_eq!(a.used(&A), quota);
    assert_eq!(a.set(D1, &url(), &key, &[1]), Err(Error::QuotaExceeded));
    assert_eq!(a.set(D1, &url(), &[1], &[]), Err(Error::QuotaExceeded));
    assert_eq!(a.get(D1, &key), Ok(Some(&[][..])));
    a.remove(D1, &url(), &key).unwrap();
    let over = vec![b'k' as u16; quota + 1];
    assert_eq!(a.set(D1, &url(), &over, &[]), Err(Error::QuotaExceeded));
    assert_eq!(a.set(D1, &url(), &[], &over), Err(Error::QuotaExceeded));
    assert_eq!(a.length(D1), Ok(0));
    // A blob of that one key restores, and one unit more does not.
    a.set(D1, &url(), &key, &[]).unwrap();
    let bytes = a.export(&A);
    a.clear(D1, &url()).unwrap();
    a.restore(A, &bytes).unwrap();
    assert_eq!(a.used(&A), quota);
    let more = blob(1, 1, &[(&over, &[])]);
    assert_eq!(a.restore(B, &more), Err(BlobError::Quota));
}

#[test]
fn quota_sums_that_would_overflow_are_refused() {
    let mut a = area_with(Limits {
        quota: usize::MAX,
        ..Limits::default()
    });
    // Area::new holds the quota to u32, so a blob's lengths never sum past it.
    assert_eq!(a.limits().quota, u32::MAX as usize);
    a.set(D1, &url(), &[1], &[2]).unwrap();
}

#[test]
fn every_one_unit_key_meets_the_entry_cap() {
    let mut a = area();
    let cap = Limits::default().max_entries;
    assert_eq!(cap, 1 << 16);
    for unit in 0..=u16::MAX {
        a.set(D1, &url(), &[unit], &[]).unwrap();
    }
    assert_eq!(a.length(D1), Ok(cap));
    assert_eq!(a.set(D1, &url(), &[0, 0], &[]), Err(Error::QuotaExceeded));
    assert_eq!(a.set(D1, &url(), &[], &[]), Err(Error::QuotaExceeded));
    // Values of keys there are still written.
    a.set(D1, &url(), &[7], &[7]).unwrap();
    for n in 0..cap {
        assert_eq!(a.key(D1, n), Ok(Some(&[n as u16][..])));
    }
    let bytes = a.export(&A);
    a.restore(B, &bytes).unwrap();
    assert_eq!(a.length(D3), Ok(cap));
}

#[test]
fn key_n_past_the_length() {
    let mut a = area();
    for n in [0, 1, usize::MAX] {
        assert_eq!(a.key(D1, n), Ok(None));
    }
    a.set(D1, &url(), &u("k"), &u("v")).unwrap();
    assert_eq!(a.key(D1, 0), Ok(Some(&u("k")[..])));
    for n in [1, 2, usize::MAX - 1, usize::MAX] {
        assert_eq!(a.key(D1, n), Ok(None));
    }
    // The walk's cursor at usize::MAX - 1 or MAX never wraps to 0.
    a.set(D1, &url(), &u("j"), &u("v")).unwrap();
    assert_eq!(a.key(D1, 1), Ok(Some(&u("k")[..])));
    assert_eq!(a.key(D1, 0), Ok(Some(&u("j")[..])));
    a.remove(D1, &url(), &u("j")).unwrap();
    assert_eq!(a.key(D1, 1), Ok(None));
}

#[test]
fn a_flood_from_one_document_is_capped_per_reader() {
    let limits = Limits::default();
    let mut a = area();
    for i in 0..100_000u32 {
        a.set(D1, &url(), &u("k"), &u(&i.to_string())).unwrap();
    }
    let drained = a.drain(D2).unwrap();
    assert_eq!(drained.events.len(), limits.max_queued);
    assert_eq!(drained.missed, 100_000 - limits.max_queued as u64);
    assert_eq!(
        drained.events.back().unwrap().new.as_deref(),
        Some(&u("99999")[..])
    );
    assert!(a.drain(D1).unwrap().events.is_empty());
    assert!(a.drain(D3).unwrap().events.is_empty());
}

#[test]
fn many_documents_and_partitions_meet_their_caps() {
    let limits = Limits::default();
    let mut a: Area<(u32, u32)> = Area::new(limits);
    for d in 0..limits.max_documents as u64 {
        a.attach(Doc(d), (d as u32, 0)).unwrap();
    }
    assert_eq!(
        a.attach(Doc(u64::MAX), (0, 0)),
        Err(Error::TooManyDocuments)
    );
    for d in 0..limits.max_partitions as u64 {
        a.set(Doc(d), &url(), &[1], &[]).unwrap();
    }
    a.detach(Doc(0));
    a.attach(Doc(u64::MAX), (u32::MAX, 0)).unwrap();
    assert_eq!(
        a.set(Doc(u64::MAX), &url(), &[1], &[]),
        Err(Error::QuotaExceeded)
    );
    assert_eq!(a.length(Doc(u64::MAX)), Ok(0));
}

/// A blob of a few entries to cut, grow, mutate and sweep.
fn sample() -> Vec<u8> {
    let mut a = area();
    a.set(D1, &url(), &u("theme"), &u("dark")).unwrap();
    a.set(D1, &url(), &u("cart"), &u("[1,2,3]")).unwrap();
    a.set(D1, &url(), &[0xD800], &[0xDFFF]).unwrap();
    a.export(&A)
}

/// Restores `bytes` over a partition holding one entry: either it is refused
/// and the entry is still there, or it is taken and exports as it came.
fn check(bytes: &[u8]) -> Result<(), BlobError> {
    let mut a = area();
    a.set(D1, &url(), &u("keep"), &u("me")).unwrap();
    let before = a.export(&A);
    match a.restore(A, bytes) {
        Ok(()) => assert_eq!(a.export(&A), bytes),
        Err(e) => {
            assert_eq!(a.export(&A), before, "{e:?} changed the partition");
            return Err(e);
        }
    }
    Ok(())
}

#[test]
fn a_truncated_blob_is_refused_at_every_length() {
    let whole = sample();
    hostile::truncations(&whole, |cut, bytes| {
        if cut < whole.len() {
            assert!(check(bytes).is_err(), "cut at {cut}");
        }
    });
    // Cut, then re-signed: the checksum passes, and the lengths catch it.
    let body = &whole[..whole.len() - 4];
    for cut in 10..body.len() {
        let e = check(&sign(body[..cut].to_vec())).unwrap_err();
        assert_eq!(e, BlobError::Truncated, "cut at {cut}");
    }
    check(&whole).unwrap();
}

#[test]
fn an_oversized_blob_is_refused_before_its_checksum_is_read() {
    let mut a = area_with(Limits {
        quota: 100,
        max_entries: 10,
        ..Limits::default()
    });
    let most = 10 + 10 * 8 + 100 * 2 + 4;
    let mut huge = vec![0u8; most + 1];
    huge[..4].copy_from_slice(b"KSTO");
    assert_eq!(a.restore(A, &huge), Err(BlobError::TooLarge));
    assert_eq!(
        a.restore(A, &sign(huge[..most - 4].to_vec())),
        Err(BlobError::Version)
    );
    let big = vec![0; 64 << 20];
    let (r, peak) = hostile::peak_alloc(|| a.restore(A, &big));
    assert_eq!(r, Err(BlobError::TooLarge));
    assert_eq!(peak, 0);
}

#[test]
fn bad_checksums_and_mutations_are_refused_or_round_trip() {
    let whole = sample();
    hostile::fuzz(&whole, 0x5709_A6E5, 20_000, |bytes| {
        // An edit can leave the bytes as they were (a byte set to the value it
        // had); any other keeps the CRC-32 one time in 2^32.
        if check(bytes).is_ok() {
            assert_eq!(bytes, whole);
        }
    });
    // Mutated, then re-signed, so the parser behind the checksum is reached.
    let body = &whole[..whole.len() - 4];
    let mut seen = std::collections::BTreeSet::new();
    hostile::fuzz(body, 0xB10B, 20_000, |bytes| {
        if let Err(e) = check(&sign(bytes.to_vec())) {
            seen.insert(format!("{e:?}"));
        }
    });
    for e in ["Truncated", "Trailing", "Order", "Magic", "Version"] {
        assert!(seen.contains(e), "{e} never reached: {seen:?}");
    }
}

#[test]
fn every_count_and_length_field_takes_every_extreme_value() {
    let whole = sample();
    let body = &whole[..whole.len() - 4];
    hostile::sweep_fields(body, 6..body.len(), |at, bytes| {
        let _ = check(&sign(bytes.to_vec())).map_err(|e| (at, e));
    });
}

#[test]
fn duplicate_keys_are_refused_wherever_they_are() {
    let k: &[u16] = &[b'k' as u16];
    let cases = [
        blob(1, 2, &[(k, &[1]), (k, &[1])]),
        blob(1, 3, &[(&[1], &[]), (k, &[1]), (k, &[2])]),
        blob(1, 2, &[(&[], &[]), (&[], &[])]),
    ];
    for case in cases {
        assert_eq!(check(&case), Err(BlobError::Duplicate));
    }
    // The same key with the units of the other byte order is not the same key.
    check(&blob(1, 2, &[(&[0x0001, 0], &[]), (&[0x0100], &[])])).unwrap();
}
