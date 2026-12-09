//! The encoding preserves the order: for every pair of keys, comparing the
//! encodings as bytes gives what the spec's comparison gives (written out in
//! `common::spec_cmp`, apart from the crate's `Ord`, which must agree too).
//! Generated keys nest arrays and are drawn from pools that hold -0, ±Inf,
//! empty strings, binary and arrays, surrogates paired and lone, every unit
//! form's boundaries, and 0x00, 0xFE and 0xFF bytes.

mod common;
use std::cmp::Ordering;

use common::*;
use kaiidbkey::{Key, View};

fn check_pair(x: &Key, y: &Key, ex: &[u8], ey: &[u8]) -> Ordering {
    let want = spec_cmp(x, y);
    assert_eq!(x.cmp(y), want, "Ord of {x:?} and {y:?}");
    assert_eq!(
        ex.cmp(ey),
        want,
        "bytes of {x:?} and {y:?}: {ex:x?} {ey:x?}"
    );
    assert_eq!(y.cmp(x), want.reverse());
    want
}

/// Whether `k` or something inside it satisfies `f`.
fn has(k: &Key, f: &impl Fn(&Key) -> bool) -> bool {
    f(k) || matches!(k.view(), View::Array(items) if items.iter().any(|i| has(i, f)))
}

#[test]
fn byte_order_is_key_order_over_a_million_generated_pairs() {
    let mut r = Rng(0x1DB_0001);
    let keys: Vec<Key> = (0..1500).map(|_| random_key(&mut r, 0)).collect();
    let encs: Vec<Vec<u8>> = keys.iter().map(Key::encode).collect();
    let mut seen = [0usize; 3];
    for i in 0..keys.len() {
        for j in i..keys.len() {
            let o = check_pair(&keys[i], &keys[j], &encs[i], &encs[j]);
            seen[(o as i8 + 1) as usize] += 1;
        }
    }
    // Each answer comes up often, ties between different draws included.
    assert!(seen[0] > 100_000 && seen[2] > 100_000, "{seen:?}");
    assert!(seen[1] > 1500 + 3000, "{seen:?}");

    // The draws hold every edge the order must get right.
    let any = |f: &dyn Fn(&Key) -> bool| keys.iter().any(|k| has(k, &|x: &Key| f(x)));
    assert!(any(&|k| k.depth() >= 3), "nested arrays");
    assert!(any(&|k| matches!(k.view(), View::Array([]))), "empty array");
    assert!(
        any(&|k| matches!(k.view(), View::String([]))),
        "empty string"
    );
    assert!(
        any(&|k| matches!(k.view(), View::Binary([]))),
        "empty binary"
    );
    assert!(any(&|k| k.view() == View::Number(f64::INFINITY)));
    assert!(any(&|k| k.view() == View::Number(f64::NEG_INFINITY)));
    // -0 was asked for (it became 0), and lone surrogates and both bytes are in.
    assert!(any(
        &|k| matches!(k.view(), View::String(u) if u.iter().any(|&c| (0xD800..0xE000).contains(&c)))
    ));
    assert!(any(
        &|k| matches!(k.view(), View::Binary(x) if x.contains(&0) && x.contains(&0xFF))
    ));
}

#[test]
fn every_pair_of_edge_keys_and_of_two_element_arrays_of_them() {
    let edges = edges();
    let encs: Vec<Vec<u8>> = edges.iter().map(Key::encode).collect();
    for (x, ex) in edges.iter().zip(&encs) {
        for (y, ey) in edges.iter().zip(&encs) {
            check_pair(x, y, ex, ey);
        }
    }
    // Pairs inside arrays: an element's end must sort below the next element.
    let few: Vec<&Key> = edges.iter().step_by(3).collect();
    let mut pairs = vec![];
    for x in &few {
        for y in &few {
            pairs.push(a(vec![(*x).clone(), (*y).clone()]));
            pairs.push(a(vec![a(vec![(*x).clone()]), (*y).clone()]));
        }
        pairs.push(a(vec![(*x).clone()]));
    }
    let encs: Vec<Vec<u8>> = pairs.iter().map(Key::encode).collect();
    for (x, ex) in pairs.iter().zip(&encs) {
        for (y, ey) in pairs.iter().zip(&encs) {
            check_pair(x, y, ex, ey);
        }
    }
}

#[test]
fn sorting_by_bytes_sorts_by_key() {
    let mut r = Rng(0x1DB_0002);
    let mut keys: Vec<Key> = (0..4000).map(|_| random_key(&mut r, 0)).collect();
    let mut encs: Vec<Vec<u8>> = keys.iter().map(Key::encode).collect();
    keys.sort_by(spec_cmp);
    encs.sort();
    for (k, e) in keys.iter().zip(&encs) {
        assert_eq!(&k.encode(), e);
    }
}

#[test]
fn decode_then_encode_is_identity_and_encode_then_decode_gives_the_key() {
    let mut r = Rng(0x1DB_0003);
    let mut keys: Vec<Key> = (0..5000).map(|_| random_key(&mut r, 0)).collect();
    keys.extend(edges());
    for k in &keys {
        let e = k.encode();
        assert_eq!(e.len(), k.encoded_len());
        let back = dec(&e).unwrap_or_else(|err| panic!("{err:?} for {k:?}: {e:x?}"));
        assert!(identical(&back, k), "{k:?} came back {back:?}");
        assert_eq!(back.encode(), e);
        // encode_into appends.
        let mut out = vec![0xAA];
        k.encode_into(&mut out);
        assert_eq!((out[0], &out[1..]), (0xAA, &e[..]));
    }
}

#[test]
fn negative_zero_is_zero_in_value_order_and_bytes() {
    for (z, nz) in [(n(0.0), n(-0.0)), (d(0.0), d(-0.0))] {
        assert_eq!(z, nz);
        assert_eq!(z.encode(), nz.encode());
        assert!(identical(&z, &nz), "-0 is kept as 0");
    }
    let x = a(vec![n(-0.0), t("a")]);
    let y = a(vec![n(0.0), t("a")]);
    assert_eq!((x.cmp(&y), x.encode()), (Ordering::Equal, y.encode()));
}
