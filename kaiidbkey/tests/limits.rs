//! `convert` and `Key::decode` count a key alike: whatever `convert` takes
//! under some `Limits`, `decode` takes back under the same ones, so a store
//! never writes a key it then refuses to read. The bytes and arrays `convert`
//! counts are the key's own, exactly.

mod common;
use common::*;
use kaiidbkey::{ConvertError, DecodeError, Key, KeyError, Limits, Value, View, convert};

/// A heap whose array `i` holds numbers, dates, strings, binary and arrays
/// after it, shared at random (so `[a, a]` comes up), and no cycle.
fn random_heap(r: &mut Rng) -> TestHeap {
    let mut h = TestHeap::default();
    let arrays = 1 + r.below(6) as usize;
    for i in 0..arrays {
        let later = (arrays - i - 1) as u64;
        let mut els = vec![];
        for _ in 0..r.below(5) {
            els.push(match r.below(6) {
                0 => El::Num(r.pick(NUMBERS)),
                1 => El::Date(r.pick(DATES)),
                2 => El::Str((0..r.below(4)).map(|_| r.pick(UNITS)).collect()),
                3 => El::Bin(Some((0..r.below(4)).map(|_| r.pick(BYTES)).collect())),
                _ if later > 0 => El::Arr(i + 1 + r.below(later) as usize),
                _ => El::Str(vec![]),
            });
        }
        h.add(els);
    }
    h
}

/// The arrays in `k`, each place one sits counted.
fn arrays(k: &Key) -> usize {
    match k.view() {
        View::Array(items) => 1 + items.iter().map(arrays).sum::<usize>(),
        _ => 0,
    }
}

/// `x - 1`, `x` or `x + 1` (never below 0).
fn near(r: &mut Rng, x: usize) -> usize {
    (x + r.below(3) as usize).saturating_sub(1)
}

#[test]
fn whatever_convert_accepts_decodes_under_the_same_limits() {
    let mut r = Rng(0x1DB_0007);
    let (mut taken, mut full, mut refused) = (0, 0, 0);
    for _ in 0..20_000 {
        let h = random_heap(&mut r);
        let whole = convert(&h, Value::Array(0), &Limits::default()).unwrap();
        // Each limit fits the key, just, or is one short.
        let limits = Limits {
            max_encoded: near(&mut r, whole.encoded_len()),
            max_depth: near(&mut r, whole.depth()),
            max_arrays: near(&mut r, arrays(&whole)),
        };
        match convert(&h, Value::Array(0), &limits) {
            Ok(k) => {
                let e = k.encode();
                let back = Key::decode(&e, &limits);
                let back = back.unwrap_or_else(|err| panic!("{k:?} {limits:?}: {err:?}"));
                assert!(identical(&back, &k) && identical(&k, &whole));
                taken += 1;
                full += usize::from(e.len() == limits.max_encoded);
            }
            Err(ConvertError::Invalid(e)) => {
                use KeyError::*;
                assert!(matches!(e, TooLarge | TooDeep | TooManyArrays), "{e:?}");
                refused += 1;
            }
            Err(ConvertError::Thrown(e)) => panic!("{e}"),
        }
    }
    assert!(
        taken > 2000 && full > 1000 && refused > 2000,
        "{taken} {full} {refused}"
    );
}

#[test]
fn convert_counts_the_bytes_and_arrays_of_the_key_exactly() {
    let mut r = Rng(0x1DB_0008);
    let at = |h: &TestHeap, limits: Limits| convert(h, Value::Array(0), &limits);
    for _ in 0..5_000 {
        let h = random_heap(&mut r);
        let whole = convert(&h, Value::Array(0), &Limits::default()).unwrap();
        let (len, count) = (whole.encoded_len(), arrays(&whole));
        let bytes = |max_encoded| Limits {
            max_encoded,
            ..Limits::default()
        };
        assert!(at(&h, bytes(len)).is_ok());
        let short = at(&h, bytes(len - 1));
        assert_eq!(short, Err(ConvertError::Invalid(KeyError::TooLarge)));
        // A shared array counts each time it is met.
        let ids = |max_arrays| Limits {
            max_arrays,
            ..Limits::default()
        };
        assert!(at(&h, ids(count)).is_ok());
        let short = at(&h, ids(count - 1));
        assert_eq!(short, Err(ConvertError::Invalid(KeyError::TooManyArrays)));
    }
}

#[test]
fn a_key_built_by_hand_takes_no_limits_so_store_keys_come_from_convert() {
    let long = vec![0x61u16; 1 << 20];
    let k = Key::string(&long);
    assert_eq!(k.encoded_len(), (1 << 20) + 2);
    let limits = Limits::default();
    assert_eq!(
        Key::decode(&k.encode(), &limits),
        Err(DecodeError::TooLarge)
    );
    let h = TestHeap::default();
    assert_eq!(
        convert(&h, Value::String(&long), &limits),
        Err(ConvertError::Invalid(KeyError::TooLarge))
    );
}
