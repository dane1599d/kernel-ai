//! The page is the adversary: NaN, the infinities, arrays that contain
//! themselves or nest without end, 10^5 elements, lone surrogates, and the
//! decoder fed truncated, overlong, second-form and random bytes.

mod common;
use std::cell::Cell;
use std::collections::BTreeSet;

use common::*;
use kaiidbkey::{
    ConvertError, DecodeError, Heap, Key, KeyError, Limits, MAX_DEPTH, Value, View, convert,
};

type Res = Result<Key, ConvertError<&'static str>>;

fn conv(h: &impl Heap<Ref = usize, Error = &'static str>, v: Value<'_, usize>) -> Res {
    convert(h, v, &Limits::default())
}

fn invalid(e: KeyError) -> Res {
    Err(ConvertError::Invalid(e))
}

/// The bytes a number (0x10) or date (0x20) with these bits is written as.
fn form(tag: u8, bits: u64) -> Vec<u8> {
    let e = if bits >> 63 == 0 {
        bits | 1 << 63
    } else {
        !bits
    };
    let mut v = vec![tag];
    v.extend_from_slice(&e.to_be_bytes());
    v
}

/// A heap of arrays made on demand, each new: on level `l`, array `r`'s
/// element `i` is the array `r * width + i` of level `l + 1`, so no id is met
/// twice. Arrays on the last level are empty; with no last level the tree is
/// endless.
struct Endless {
    width: u64,
    levels: u64,
    reads: Cell<u64>,
}

impl Endless {
    fn new(width: u64, levels: u64) -> Self {
        Endless {
            width,
            levels,
            reads: Cell::new(0),
        }
    }
}

impl Heap for Endless {
    type Ref = (u64, u64);
    type Error = ();
    fn length(&self, (level, _): (u64, u64)) -> Result<u64, ()> {
        Ok(if level + 1 < self.levels {
            self.width
        } else {
            0
        })
    }
    fn element(&self, (level, r): (u64, u64), i: u64) -> Result<Option<Value<'_, (u64, u64)>>, ()> {
        self.reads.set(self.reads.get() + 1);
        Ok(Some(Value::Array((
            level + 1,
            r.wrapping_mul(self.width).wrapping_add(i),
        ))))
    }
}

/// Array `l` holds array `l + 1` twice, down to an empty array at `levels`:
/// `levels + 1` arrays, met 2^(levels + 1) - 1 times in all.
struct Doubling {
    levels: u64,
    reads: Cell<u64>,
}

impl Heap for Doubling {
    type Ref = u64;
    type Error = ();
    fn length(&self, l: u64) -> Result<u64, ()> {
        Ok(if l < self.levels { 2 } else { 0 })
    }
    fn element(&self, l: u64, _: u64) -> Result<Option<Value<'_, u64>>, ()> {
        self.reads.set(self.reads.get() + 1);
        Ok(Some(Value::Array(l + 1)))
    }
}

/// One array that claims a length and holds numbers.
struct Claims {
    len: u64,
    reads: Cell<u64>,
}

impl Heap for Claims {
    type Ref = u8;
    type Error = ();
    fn length(&self, _: u8) -> Result<u64, ()> {
        Ok(self.len)
    }
    fn element(&self, _: u8, i: u64) -> Result<Option<Value<'_, u8>>, ()> {
        self.reads.set(self.reads.get() + 1);
        Ok(Some(Value::Number(i as f64)))
    }
}

#[test]
fn nan_is_no_key_however_it_comes() {
    let nans = [
        0x7FF8_0000_0000_0000,
        0x7FF0_0000_0000_0001,
        0x7FFF_FFFF_FFFF_FFFF,
        0xFFF0_0000_0000_0001,
        0xFFFF_FFFF_FFFF_FFFF,
    ];
    for bits in nans {
        let x = f64::from_bits(bits);
        assert_eq!(Key::number(x), Err(KeyError::NaN));
        assert_eq!(Key::date(x), Err(KeyError::NaN));
        let mut h = TestHeap::default();
        assert_eq!(conv(&h, Value::Number(x)), invalid(KeyError::NaN));
        // An invalid Date's time value is NaN.
        assert_eq!(conv(&h, Value::Date(x)), invalid(KeyError::NaN));
        let id = h.add(vec![El::Num(1.0), El::Str(vec![]), El::Num(x)]);
        assert_eq!(conv(&h, Value::Array(id)), invalid(KeyError::NaN));
        for tag in [0x10, 0x20] {
            assert_eq!(dec(&form(tag, bits)), Err(DecodeError::NaN), "{bits:x}");
            let mut inside = vec![0x50];
            inside.extend(form(tag, bits));
            inside.push(0);
            assert_eq!(dec(&inside), Err(DecodeError::NaN));
        }
    }
    // The two ends of the written forms are NaNs too.
    for e in [[0u8; 8], [0xFF; 8]] {
        assert_eq!(dec(&[&[0x10][..], &e[..]].concat()), Err(DecodeError::NaN));
    }
}

#[test]
fn infinities_are_keys_at_the_ends_of_the_numbers() {
    let (lo, hi) = (n(f64::NEG_INFINITY), n(f64::INFINITY));
    assert!(lo < n(f64::MIN) && n(f64::MAX) < hi && lo < hi);
    // Still numbers: below every date, the earliest included.
    assert!(hi < d(-8.64e15));
    assert_eq!(
        lo.encode(),
        [0x10, 0x00, 0x0F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]
    );
    assert_eq!(hi.encode(), [0x10, 0xFF, 0xF0, 0, 0, 0, 0, 0, 0]);
    for k in [&lo, &hi] {
        assert!(identical(&dec(&k.encode()).unwrap(), k));
    }
    let h = TestHeap::default();
    assert_eq!(conv(&h, Value::Number(f64::INFINITY)), Ok(hi));
    assert_eq!(conv(&h, Value::Number(f64::NEG_INFINITY)), Ok(lo));
    // No Date holds an infinity.
    assert_eq!(Key::date(f64::INFINITY), Err(KeyError::NotATime));
    assert_eq!(
        conv(&h, Value::Date(f64::NEG_INFINITY)),
        invalid(KeyError::NotATime)
    );
    assert_eq!(
        dec(&form(0x20, f64::INFINITY.to_bits())),
        Err(DecodeError::NotATime)
    );
}

#[test]
fn an_array_that_contains_itself_is_refused_by_its_id() {
    let mut h = TestHeap::default();
    // a = [1, a]
    h.add(vec![El::Num(1.0), El::Arr(0)]);
    assert_eq!(conv(&h, Value::Array(0)), invalid(KeyError::Repeated));
    // b = [[[b]]], and a cycle below the top: c = [1, [d]], d = [c2], c2 = [d]
    h.arrays = vec![vec![El::Arr(1)], vec![El::Arr(2)], vec![El::Arr(0)]];
    assert_eq!(conv(&h, Value::Array(0)), invalid(KeyError::Repeated));
    h.arrays = vec![
        vec![El::Num(1.0), El::Arr(1)],
        vec![El::Arr(2)],
        vec![El::Arr(1)],
    ];
    assert_eq!(conv(&h, Value::Array(0)), invalid(KeyError::Repeated));
    // Refused by its id whatever the limits allow.
    let open = Limits {
        max_arrays: usize::MAX,
        max_encoded: usize::MAX,
        ..Limits::default()
    };
    assert_eq!(
        convert(&h, Value::Array(0), &open),
        invalid(KeyError::Repeated)
    );
}

#[test]
fn the_same_array_twice_side_by_side_is_a_key_as_browsers_make_it() {
    // The spec's `seen` set is never emptied, so it would refuse these;
    // browsers take them, and so does this, reading the shared array again.
    let mut h = TestHeap::default();
    let inner = h.add(vec![El::Num(1.0)]);
    let twice = h.add(vec![El::Arr(inner), El::Arr(inner)]);
    let wrapped = h.add(vec![El::Arr(inner)]);
    let below = h.add(vec![El::Arr(inner), El::Arr(wrapped)]);
    let one = a(vec![n(1.0)]);
    let want = a(vec![one.clone(), one.clone()]);
    assert_eq!(conv(&h, Value::Array(twice)), Ok(want));
    let want = a(vec![one.clone(), a(vec![one.clone()])]);
    assert_eq!(conv(&h, Value::Array(below)), Ok(want));
    // An array that contains itself is still refused beside a shared one:
    // t = [s, t] with s = [1], and u = [s, [s, u]].
    let t = h.arrays.len();
    h.add(vec![El::Arr(inner), El::Arr(t)]);
    assert_eq!(conv(&h, Value::Array(t)), invalid(KeyError::Repeated));
    let u = h.arrays.len();
    h.add(vec![El::Arr(inner), El::Arr(u + 1)]);
    h.add(vec![El::Arr(inner), El::Arr(u)]);
    assert_eq!(conv(&h, Value::Array(u)), invalid(KeyError::Repeated));
    // Each time an array is met it counts: [a, a] is three arrays.
    let cap = |max_arrays| Limits {
        max_arrays,
        ..Limits::default()
    };
    assert!(convert(&h, Value::Array(twice), &cap(3)).is_ok());
    assert_eq!(
        convert(&h, Value::Array(twice), &cap(2)),
        invalid(KeyError::TooManyArrays)
    );
    // So a DAG that doubles at every level stops at the array cap, not after
    // 2^61 reads: the 10,000 arrays allowed, and the read that met one more.
    let h = Doubling {
        levels: 60,
        reads: Cell::new(0),
    };
    let r = convert(&h, Value::Array(0), &Limits::default());
    assert_eq!(r, Err(ConvertError::Invalid(KeyError::TooManyArrays)));
    assert_eq!(h.reads.get(), 10_000);
    // Under the cap it is a key: 11 levels, 2^11 - 1 empty arrays met.
    let h = Doubling {
        levels: 10,
        reads: Cell::new(0),
    };
    let k = convert(&h, Value::Array(0), &Limits::default()).unwrap();
    assert_eq!((k.depth(), k.encoded_len()), (11, 2 * 2047));
    let r = convert(&h, Value::Array(0), &cap(2046));
    assert_eq!(r, Err(ConvertError::Invalid(KeyError::TooManyArrays)));
    // Two arrays with the same elements are two ids, and fine.
    let mut h = TestHeap::default();
    let x = h.add(vec![El::Num(1.0)]);
    let y = h.add(vec![El::Num(1.0)]);
    let both = h.add(vec![El::Arr(x), El::Arr(y)]);
    assert_eq!(
        conv(&h, Value::Array(both)),
        Ok(a(vec![a(vec![n(1.0)]), a(vec![n(1.0)])]))
    );
}

#[test]
fn an_endless_chain_of_new_arrays_stops_at_the_depth_cap() {
    let h = Endless::new(1, u64::MAX);
    let r = convert(&h, Value::Array((0, 0)), &Limits::default());
    assert_eq!(r, Err(ConvertError::Invalid(KeyError::TooDeep)));
    // The 64 arrays allowed each read their element; the 65th is refused unread.
    assert_eq!(h.reads.get(), MAX_DEPTH as u64);
    // A lower cap stops sooner, and no limit goes past MAX_DEPTH.
    let h = Endless::new(1, u64::MAX);
    let three = Limits {
        max_depth: 3,
        ..Limits::default()
    };
    assert_eq!(
        convert(&h, Value::Array((0, 0)), &three),
        Err(ConvertError::Invalid(KeyError::TooDeep))
    );
    assert_eq!(h.reads.get(), 3);
    let h = Endless::new(1, u64::MAX);
    let deep = Limits {
        max_depth: usize::MAX,
        ..Limits::default()
    };
    assert_eq!(
        convert(&h, Value::Array((0, 0)), &deep),
        Err(ConvertError::Invalid(KeyError::TooDeep))
    );
    assert_eq!(h.reads.get(), MAX_DEPTH as u64);
}

#[test]
fn a_bushy_tree_of_new_arrays_stops_at_the_id_cap() {
    // Three levels of 1,000 new arrays each: 10^9 arrays, a few levels deep.
    let h = Endless::new(1000, 4);
    let r = convert(&h, Value::Array((0, 0)), &Limits::default());
    assert_eq!(r, Err(ConvertError::Invalid(KeyError::TooManyArrays)));
    assert_eq!(h.reads.get(), 10_000);
    // Under the cap the same shape is a key: 1 + 100 + 10^4 arrays.
    let h = Endless::new(100, 3);
    let wide = Limits {
        max_arrays: 10_101,
        ..Limits::default()
    };
    let k = convert(&h, Value::Array((0, 0)), &wide).unwrap();
    assert_eq!((k.depth(), k.encoded_len()), (3, 2 + 100 * (2 + 100 * 2)));
    let h = Endless::new(100, 3);
    let r = convert(&h, Value::Array((0, 0)), &Limits::default());
    assert_eq!(r, Err(ConvertError::Invalid(KeyError::TooManyArrays)));
}

#[test]
fn the_id_cap_and_the_depth_cap_hold_exactly() {
    // A root and 9,999 empty arrays: 10,000 arrays, the default cap.
    let mut h = TestHeap::default();
    h.add((1..10_000).map(El::Arr).collect());
    for _ in 1..10_000 {
        h.add(vec![]);
    }
    assert_eq!(
        conv(&h, Value::Array(0)).unwrap().view(),
        View::Array(&vec![a(vec![]); 9_999])
    );
    let next = h.add(vec![]);
    h.arrays[0].push(El::Arr(next));
    assert_eq!(conv(&h, Value::Array(0)), invalid(KeyError::TooManyArrays));

    // MAX_DEPTH arrays deep is a key; one more is not, however it is made.
    let mut k = n(1.0);
    for _ in 0..MAX_DEPTH {
        k = a(vec![k]);
    }
    assert_eq!(k.depth(), MAX_DEPTH);
    let e = k.encode();
    assert!(identical(&dec(&e).unwrap(), &k));
    assert_eq!(Key::array(vec![k.clone()]), Err(KeyError::TooDeep));
    let deeper = [&[0x50][..], &e[..], &[0x00][..]].concat();
    assert_eq!(dec(&deeper), Err(DecodeError::TooDeep));
    let mut h = TestHeap::default();
    for i in 0..MAX_DEPTH {
        h.add(vec![El::Arr(i + 1)]);
    }
    h.add(vec![El::Num(1.0)]);
    assert_eq!(conv(&h, Value::Array(1)), Ok(k));
    assert_eq!(conv(&h, Value::Array(0)), invalid(KeyError::TooDeep));
}

#[test]
fn a_million_nested_arrays_are_refused_at_the_depth_cap_without_recursing() {
    let open = vec![0x50u8; 1_000_000];
    assert_eq!(dec(&open), Err(DecodeError::TooDeep));
    let closed = [vec![0x50u8; 500_000], vec![0x00; 500_000]].concat();
    assert_eq!(dec(&closed), Err(DecodeError::TooDeep));
    let fits = [vec![0x50u8; MAX_DEPTH], vec![0x00; MAX_DEPTH]].concat();
    assert_eq!(dec(&fits).unwrap().depth(), MAX_DEPTH);
}

#[test]
fn a_hundred_thousand_elements_convert_encode_decode_and_compare() {
    let mut h = TestHeap::default();
    h.add((0..100_000).map(|i| El::Num(f64::from(i))).collect());
    let k = conv(&h, Value::Array(0)).unwrap();
    let e = k.encode();
    assert_eq!(e.len(), 2 + 9 * 100_000);
    assert!(identical(&dec(&e).unwrap(), &k));
    // One more element sorts after; a larger last one too.
    h.arrays[0].push(El::Num(0.0));
    let longer = conv(&h, Value::Array(0)).unwrap();
    h.arrays[0].pop();
    *h.arrays[0].last_mut().unwrap() = El::Num(1e9);
    let larger = conv(&h, Value::Array(0)).unwrap();
    assert!(k < longer && k < larger && longer < larger);
    assert!(e < longer.encode() && e < larger.encode() && longer.encode() < larger.encode());

    // As many strings, binaries and (with a larger id cap) arrays.
    let strings = a((0..100_000u32)
        .map(|i| s(&[(i % 0x10000) as u16]))
        .collect());
    let bins = a((0..100_000u32).map(|i| b(&[i as u8])).collect());
    for k in [&strings, &bins] {
        assert!(identical(&dec(&k.encode()).unwrap(), k));
    }
    let mut h = TestHeap::default();
    h.add((1..=100_000).map(El::Arr).collect());
    for _ in 0..100_000 {
        h.add(vec![]);
    }
    assert_eq!(conv(&h, Value::Array(0)), invalid(KeyError::TooManyArrays));
    let wide = Limits {
        max_arrays: 100_001,
        ..Limits::default()
    };
    let k = convert(&h, Value::Array(0), &wide).unwrap();
    assert_eq!(k.encoded_len(), 2 + 2 * 100_000);
}

#[test]
fn a_length_of_two_to_the_53_is_refused_before_an_element_is_read() {
    let h = Claims {
        len: (1 << 53) - 1,
        reads: Cell::new(0),
    };
    assert_eq!(
        convert(&h, Value::Array(0), &Limits::default()),
        Err(ConvertError::Invalid(KeyError::TooLarge))
    );
    assert_eq!(h.reads.get(), 0);
    // The budget is exact: each element is at least 2 bytes.
    let mut hs = TestHeap::default();
    hs.add(vec![El::Str(vec![]); 10]);
    let tight = Limits {
        max_encoded: 2 + 2 * 10,
        ..Limits::default()
    };
    assert!(convert(&hs, Value::Array(0), &tight).is_ok());
    hs.arrays[0].push(El::Str(vec![]));
    assert_eq!(
        convert(&hs, Value::Array(0), &tight),
        invalid(KeyError::TooLarge)
    );
    // An array is 2 bytes of its own, its tag and its end: [[""]] is 6, so a
    // cap of 6 takes it and 5 does not (counting an array as 1 byte would).
    let mut hs = TestHeap::default();
    let inner = hs.add(vec![El::Str(vec![])]);
    let outer = hs.add(vec![El::Arr(inner)]);
    let cap = |max_encoded| Limits {
        max_encoded,
        ..Limits::default()
    };
    let k = convert(&hs, Value::Array(outer), &cap(6)).unwrap();
    assert_eq!(k.encode(), [0x50, 0x50, 0x30, 0x00, 0x00, 0x00]);
    assert_eq!(
        convert(&hs, Value::Array(outer), &cap(5)),
        invalid(KeyError::TooLarge)
    );
    // Numbers are 9 bytes: the cap stops them as they come.
    let h = Claims {
        len: 400,
        reads: Cell::new(0),
    };
    let r = convert(
        &h,
        Value::Array(0),
        &Limits {
            max_encoded: 2 + 9 * 100,
            ..Limits::default()
        },
    );
    assert_eq!(r, Err(ConvertError::Invalid(KeyError::TooLarge)));
    assert_eq!(h.reads.get(), 101);
}

#[test]
fn a_string_or_binary_past_the_cap_is_refused_and_so_is_input_past_it() {
    let cap = Limits {
        max_encoded: 100,
        ..Limits::default()
    };
    let h = TestHeap::default();
    assert!(convert(&h, Value::String(&[0x61; 98]), &cap).is_ok());
    assert_eq!(
        convert(&h, Value::String(&[0x61; 99]), &cap),
        invalid(KeyError::TooLarge)
    );
    // Three bytes a unit above 0x407E.
    assert!(convert(&h, Value::String(&[0xFFFF; 32]), &cap).is_ok());
    assert_eq!(
        convert(&h, Value::String(&[0xFFFF; 33]), &cap),
        invalid(KeyError::TooLarge)
    );
    assert!(convert(&h, Value::Binary(Some(&[0xFF; 49])), &cap).is_ok());
    assert_eq!(
        convert(&h, Value::Binary(Some(&[0xFF; 50])), &cap),
        invalid(KeyError::TooLarge)
    );
    // The decoder refuses input past the cap before reading it.
    let e = s(&[0x61; 99]).encode();
    assert_eq!(Key::decode(&e, &cap), Err(DecodeError::TooLarge));
    assert_eq!(Key::decode(&e[..100], &cap), Err(DecodeError::Truncated));
}

#[test]
fn a_lone_surrogate_is_kept_as_its_code_unit_and_sorts_by_it() {
    for u in [0xD800, 0xDBFF, 0xDC00, 0xDFFF] {
        for units in [
            vec![u],
            vec![0x61, u, 0x62],
            vec![u, u],
            vec![0xDC00, 0xD800],
        ] {
            let back = dec(&s(&units).encode()).unwrap();
            assert_eq!(back.view(), View::String(&units));
            let h = TestHeap::default();
            assert_eq!(
                conv(&h, Value::String(&units)).unwrap().view(),
                View::String(&units)
            );
        }
    }
    // By code unit, not code point: U+1F600 is D83D DE00, below U+E000 and
    // U+FFFF, which a code point order would put it above.
    let emoji = t("\u{1F600}");
    assert_eq!(emoji.view(), View::String(&[0xD83D, 0xDE00]));
    for above in [
        t("\u{E000}"),
        t("\u{FFFF}"),
        s(&[0xDE00]),
        s(&[0xD83D, 0xDE00, 0]),
    ] {
        assert!(
            emoji < above && emoji.encode() < above.encode(),
            "{above:?}"
        );
    }
    for below in [s(&[0xD83D]), s(&[0xD83D, 0xDBFF]), t("\u{D7FF}")] {
        assert!(
            below < emoji && below.encode() < emoji.encode(),
            "{below:?}"
        );
    }
}

#[test]
fn every_strict_prefix_is_truncated_and_every_extra_byte_is_trailing() {
    let mut r = Rng(0x1DB_0004);
    let mut keys = edges();
    keys.extend((0..500).map(|_| random_key(&mut r, 0)));
    for k in &keys {
        let e = k.encode();
        for cut in 0..e.len() {
            assert_eq!(
                dec(&e[..cut]),
                Err(DecodeError::Truncated),
                "{k:?} cut at {cut}"
            );
        }
        for extra in [0x00, 0x10, 0x50, 0xFF] {
            let long = [&e[..], &[extra][..]].concat();
            assert_eq!(dec(&long), Err(DecodeError::Trailing), "{k:?} + {extra:x}");
        }
        // Two keys back to back are one too many.
        assert_eq!(dec(&[&e[..], &e[..]].concat()), Err(DecodeError::Trailing));
    }
}

#[test]
fn bad_tags_and_bad_units_are_refused() {
    for tag in (0..=255u8).filter(|t| ![0x10, 0x20, 0x30, 0x40, 0x50].contains(t)) {
        assert_eq!(dec(&[tag; 9]), Err(DecodeError::BadTag), "{tag:x}");
        if tag != 0 {
            assert_eq!(
                dec(&[0x50, tag, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
                Err(DecodeError::BadTag)
            );
        }
    }
    // 0x00 ends an array, but is no key.
    assert_eq!(dec(&[0x00]), Err(DecodeError::BadTag));
    // A three-byte form past U+FFFF, and first bytes no form has.
    assert_eq!(
        dec(&[0x30, 0xC0, 0xBF, 0x80, 0x00]).unwrap().view(),
        View::String(&[0xFFFF])
    );
    assert_eq!(
        dec(&[0x30, 0xC0, 0xBF, 0x81, 0x00]),
        Err(DecodeError::BadUnit)
    );
    assert_eq!(
        dec(&[0x30, 0xC0, 0xFF, 0xFF, 0x00]),
        Err(DecodeError::BadUnit)
    );
    for first in 0xC1..=0xFF {
        assert_eq!(
            dec(&[0x30, first, 0, 0, 0]),
            Err(DecodeError::BadUnit),
            "{first:x}"
        );
    }
    // Binary escapes are FF 00 and FF 01 only.
    for second in 2..=0xFF {
        assert_eq!(dec(&[0x40, 0xFF, second, 0x00]), Err(DecodeError::BadUnit));
    }
}

#[test]
fn two_encodings_of_one_key_are_refused_negative_zero_is_written_as_zero() {
    for tag in [0x10, 0x20] {
        let zero = form(tag, 0);
        let negative = form(tag, (-0.0f64).to_bits());
        assert_eq!(
            negative[1..],
            [0x7F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]
        );
        assert_eq!(dec(&negative), Err(DecodeError::NotCanonical));
        assert_eq!(dec(&zero).unwrap().encode(), zero);
        let inside = [&[0x50][..], &negative[..], &[0][..]].concat();
        assert_eq!(dec(&inside), Err(DecodeError::NotCanonical));
    }
    assert_eq!(n(-0.0).encode(), form(0x10, 0));
}

#[test]
fn every_unit_has_exactly_one_form() {
    // Every string unit form: each one taken is one code unit, met once, that
    // encodes back to the same bytes; the others are bad units.
    let mut units = BTreeSet::new();
    let mut check = |body: &[u8]| {
        let enc = [&[0x30][..], body, &[0][..]].concat();
        match dec(&enc) {
            Ok(k) => {
                let View::String(&[u]) = k.view() else {
                    panic!("{enc:x?}")
                };
                assert_eq!(k.encode(), enc);
                assert!(units.insert(u), "{u:x} has two forms");
            }
            Err(e) => assert_eq!(e, DecodeError::BadUnit, "{enc:x?}"),
        }
    };
    for f in 0x01..=0x7F {
        check(&[f]);
    }
    for f in 0x80..=0xBF {
        for x in 0..=255 {
            check(&[f, x]);
        }
    }
    for x in 0..=255 {
        for y in 0..=255 {
            check(&[0xC0, x, y]);
        }
    }
    for f in 0xC1..=0xFF {
        for x in [0x00, 0x80, 0xFF] {
            check(&[f, x, x]);
        }
    }
    assert_eq!(units.len(), 0x10000);
    // And every binary form: one per byte.
    let mut bytes = BTreeSet::new();
    let mut check = |body: &[u8]| {
        let enc = [&[0x40][..], body, &[0][..]].concat();
        match dec(&enc) {
            Ok(k) => {
                let View::Binary(&[x]) = k.view() else {
                    panic!("{enc:x?}")
                };
                assert_eq!(k.encode(), enc);
                assert!(bytes.insert(x), "{x:x} has two forms");
            }
            Err(e) => assert_eq!(e, DecodeError::BadUnit, "{enc:x?}"),
        }
    };
    for f in 0x01..=0xFE {
        check(&[f]);
    }
    for x in 0..=255 {
        check(&[0xFF, x]);
    }
    assert_eq!(bytes.len(), 256);
}

#[test]
fn every_short_byte_string_the_decoder_takes_is_canonical() {
    let mut taken = 0;
    let mut try_one = |bytes: &[u8]| {
        if let Ok(k) = dec(bytes) {
            assert_eq!(k.encode(), bytes, "{bytes:x?}");
            taken += 1;
        }
    };
    for x in 0..0x10000u32 {
        try_one(&[x as u8]);
        try_one(&[(x >> 8) as u8, x as u8]);
    }
    let alphabet = [
        0x00, 0x01, 0x10, 0x20, 0x30, 0x40, 0x50, 0x7F, 0x80, 0xBF, 0xC0, 0xC1, 0xFE, 0xFF,
    ];
    let mut buf = vec![];
    for len in 3..=5u32 {
        for mut i in 0..alphabet.len().pow(len) {
            buf.clear();
            for _ in 0..len {
                buf.push(alphabet[i % alphabet.len()]);
                i /= alphabet.len();
            }
            try_one(&buf);
        }
    }
    assert!(taken > 100, "{taken}");
}

#[test]
fn mutated_encodings_are_refused_or_are_the_canonical_form_of_what_they_say() {
    let mut r = Rng(0x1DB_0005);
    let (mut taken, mut refused) = (0, 0);
    for _ in 0..30_000 {
        let mut e = random_key(&mut r, 0).encode();
        for _ in 0..1 + r.below(3) {
            let at = r.below(e.len() as u64 + 1) as usize;
            match r.below(4) {
                0 if at < e.len() => e[at] = r.next() as u8,
                1 => e.insert(
                    at,
                    r.pick(&[0x00, 0x01, 0x10, 0x30, 0x50, 0x7F, 0x80, 0xC0, 0xFF]),
                ),
                2 if at < e.len() => {
                    e.remove(at);
                }
                _ => e.truncate(at),
            }
        }
        match dec(&e) {
            Ok(k) => {
                assert_eq!(k.encode(), e);
                taken += 1;
            }
            Err(_) => refused += 1,
        }
    }
    assert!(taken > 1000 && refused > 1000, "{taken} {refused}");
}

#[test]
fn holes_detached_buffers_other_values_and_exceptions() {
    let mut h = TestHeap::default();
    h.add(vec![El::Num(1.0), El::Hole]);
    h.add(vec![El::Bin(None)]);
    h.add(vec![El::Other]);
    h.add(vec![El::Num(1.0), El::Throw, El::Num(f64::NAN)]);
    h.add(vec![
        El::Bin(Some(vec![0, 0xFF])),
        El::Date(0.0),
        El::Str(vec![0xD800]),
    ]);
    assert_eq!(conv(&h, Value::Array(0)), invalid(KeyError::Hole));
    assert_eq!(conv(&h, Value::Array(1)), invalid(KeyError::Detached));
    assert_eq!(conv(&h, Value::Array(2)), invalid(KeyError::NotAKey));
    assert_eq!(conv(&h, Value::Other), invalid(KeyError::NotAKey));
    assert_eq!(conv(&h, Value::Binary(None)), invalid(KeyError::Detached));
    // The exception goes on as it is, and nothing after it is read.
    assert_eq!(
        conv(&h, Value::Array(3)),
        Err(ConvertError::Thrown("getter threw"))
    );
    assert_eq!(
        conv(&h, Value::Array(4)),
        Ok(a(vec![b(&[0, 0xFF]), d(0.0), s(&[0xD800])]))
    );
}

#[test]
fn dates_that_are_no_time_value_are_refused() {
    for ms in [
        0.5f64,
        -0.5,
        8.64e15 + 1.0,
        -8.64e15 - 1.0,
        1e300,
        f64::MIN_POSITIVE,
    ] {
        assert_eq!(Key::date(ms), Err(KeyError::NotATime), "{ms}");
        assert_eq!(
            dec(&form(0x20, ms.to_bits())),
            Err(DecodeError::NotATime),
            "{ms}"
        );
        // As numbers they are keys.
        assert!(identical(&dec(&form(0x10, ms.to_bits())).unwrap(), &n(ms)));
    }
    for ms in [8.64e15f64, -8.64e15, 1.0, -1.0] {
        assert!(identical(&dec(&form(0x20, ms.to_bits())).unwrap(), &d(ms)));
    }
}
