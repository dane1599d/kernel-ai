//! The persisted byte form: what export writes, and that restore reads it back.

mod common;

use common::*;
use kaistorage::{Area, BlobError, Limits};

#[test]
fn an_empty_partition_is_a_header_and_a_checksum() {
    let a = area();
    assert_eq!(a.export(&A), blob(1, 0, &[]));
    assert_eq!(a.export(&A).len(), 14);
}

#[test]
fn export_writes_the_layout_byte_for_byte() {
    let mut a = area();
    a.set(D1, &url(), &u("b"), &u("é")).unwrap();
    a.set(D1, &url(), &u("a"), &u("")).unwrap();
    let mut want = b"KSTO\x01\x00\x02\x00\x00\x00".to_vec();
    want.extend_from_slice(b"\x01\x00\x00\x00a\x00\x00\x00\x00\x00");
    want.extend_from_slice(b"\x01\x00\x00\x00b\x00\x01\x00\x00\x00\xe9\x00");
    assert_eq!(a.export(&A), sign(want));
}

#[test]
fn restore_reads_back_what_export_wrote() {
    let mut a = area();
    let units: Vec<u16> = (0..=u16::MAX).collect();
    a.set(D1, &url(), &u("k"), &u("v")).unwrap();
    a.set(D1, &url(), &u("every unit"), &units).unwrap();
    a.set(D1, &url(), &u(""), &u("empty key")).unwrap();
    a.set(D1, &url(), &[0xD800], &[0xDC00, 0xD800]).unwrap();
    let bytes = a.export(&A);
    let mut b: Area<Key> = Area::new(Limits::default());
    b.attach(D3, B).unwrap();
    b.restore(B, &bytes).unwrap();
    assert_eq!(b.export(&B), bytes);
    assert_eq!(b.used(&B), a.used(&A));
    assert_eq!(b.get(D3, &units[..0]), Ok(Some(&u("empty key")[..])));
    assert_eq!(b.get(D3, &[0xD800]), Ok(Some(&[0xDC00, 0xD800][..])));
    assert_eq!(b.get(D3, &u("every unit")), Ok(Some(&units[..])));
}

#[test]
fn restore_replaces_the_map_and_sends_no_event() {
    let mut a = area();
    a.set(D1, &url(), &u("old"), &u("x")).unwrap();
    a.drain(D2).unwrap();
    a.restore(A, &blob(1, 1, &[(&u("new"), &u("y"))])).unwrap();
    assert_eq!(a.get(D1, &u("old")), Ok(None));
    assert_eq!(a.get(D1, &u("new")), Ok(Some(&u("y")[..])));
    assert_eq!(a.used(&A), 4);
    assert!(a.drain(D2).unwrap().events.is_empty());
    a.restore(A, &blob(1, 0, &[])).unwrap();
    assert_eq!(a.length(D1), Ok(0));
}

#[test]
fn a_refused_blob_leaves_the_partition_as_it_was() {
    let mut a = area();
    a.set(D1, &url(), &u("k"), &u("v")).unwrap();
    let before = a.export(&A);
    let mut bad = a.export(&A);
    bad[12] ^= 1;
    assert_eq!(a.restore(A, &bad), Err(BlobError::Checksum));
    let dup = blob(1, 2, &[(&u("k"), &u("1")), (&u("k"), &u("2"))]);
    assert_eq!(a.restore(A, &dup), Err(BlobError::Duplicate));
    assert_eq!(a.export(&A), before);
}

#[test]
fn header_errors_are_named() {
    let a_blob = blob(1, 0, &[]);
    let mut a = area();
    let mut magic = a_blob[..a_blob.len() - 4].to_vec();
    magic[0] = b'k';
    assert_eq!(a.restore(A, &sign(magic.clone())), Err(BlobError::Magic));
    // The checksum is read first: a damaged header is damage, not another
    // format or a newer build's version.
    magic.extend_from_slice(&a_blob[a_blob.len() - 4..]);
    assert_eq!(a.restore(A, &magic), Err(BlobError::Checksum));
    let mut version = a_blob.clone();
    version[4] = 2;
    assert_eq!(a.restore(A, &version), Err(BlobError::Checksum));
    assert_eq!(a.restore(A, &blob(2, 0, &[])), Err(BlobError::Version));
    assert_eq!(a.restore(A, &blob(0, 0, &[])), Err(BlobError::Version));
    assert_eq!(a.restore(A, &a_blob[..13]), Err(BlobError::Truncated));
    assert_eq!(a.restore(A, b""), Err(BlobError::Truncated));
}

#[test]
fn keys_must_rise() {
    let mut a = area();
    let order = blob(1, 2, &[(&u("b"), &u("")), (&u("a"), &u(""))]);
    assert_eq!(a.restore(A, &order), Err(BlobError::Order));
    // Code-unit order, not code-point order: U+FF61 (one unit) sorts after
    // U+1F600 (a surrogate pair starting 0xD83D).
    let units = blob(1, 2, &[(&u("😀"), &u("")), (&u("｡"), &u(""))]);
    a.restore(A, &units).unwrap();
    assert_eq!(a.key(D1, 0), Ok(Some(&u("😀")[..])));
}

#[test]
fn the_count_must_match_the_entries() {
    let mut a = area();
    let entries: [(&[u16], &[u16]); 2] = [(&[1], &[]), (&[2], &[])];
    assert_eq!(
        a.restore(A, &blob(1, 3, &entries)),
        Err(BlobError::Truncated)
    );
    assert_eq!(
        a.restore(A, &blob(1, 1, &entries)),
        Err(BlobError::Trailing)
    );
    a.restore(A, &blob(1, 2, &entries)).unwrap();
}

#[test]
fn restore_holds_to_the_limits() {
    let limits = Limits {
        quota: 4,
        max_entries: 2,
        max_partitions: 1,
        ..Limits::default()
    };
    let mut a = area_with(limits);
    let five: [(&[u16], &[u16]); 1] = [(&[1, 2], &[3, 4, 5])];
    assert_eq!(a.restore(A, &blob(1, 1, &five)), Err(BlobError::Quota));
    let four: [(&[u16], &[u16]); 1] = [(&[1, 2], &[3, 4])];
    a.restore(A, &blob(1, 1, &four)).unwrap();
    // A count past the cap is refused before any entry is read.
    assert_eq!(a.restore(A, &blob(1, 3, &[])), Err(BlobError::Count));
    assert_eq!(a.restore(A, &blob(1, u32::MAX, &[])), Err(BlobError::Count));
    assert_eq!(a.restore(B, &blob(1, 1, &four)), Err(BlobError::Quota));
    // An empty blob for a new partition starts nothing, so it is no breach.
    a.restore(B, &blob(1, 0, &[])).unwrap();
    // The most a partition within the limits can take: header, 2 × 8 bytes of
    // lengths, 4 units and the checksum.
    let most = 10 + 16 + 8 + 4;
    let mut long = blob(1, 0, &[]);
    long.resize(most + 1, 0);
    assert_eq!(a.restore(A, &long), Err(BlobError::TooLarge));
    long.truncate(most);
    assert_eq!(a.restore(A, &long), Err(BlobError::Checksum));
}

#[test]
fn a_crc_from_elsewhere_agrees() {
    // The CRC-32 check value from the catalogue of parametrised CRCs.
    assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    let a = area();
    let bytes = a.export(&A);
    let (body, sum) = bytes.split_at(bytes.len() - 4);
    assert_eq!(sum, crc32(body).to_le_bytes());
}
