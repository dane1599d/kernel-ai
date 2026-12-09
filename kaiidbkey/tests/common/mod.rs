//! Shared helpers: key builders, the spec's comparison written out step by
//! step (independent of the crate's `Ord`), a seeded key generator with the
//! edge values, and a heap for conversions.
#![allow(dead_code)]

use std::cmp::Ordering;

use kaiidbkey::{DecodeError, Heap, Key, Limits, Value, View};

pub fn n(x: f64) -> Key {
    Key::number(x).unwrap()
}

pub fn d(ms: f64) -> Key {
    Key::date(ms).unwrap()
}

pub fn s(units: &[u16]) -> Key {
    Key::string(units)
}

pub fn t(text: &str) -> Key {
    Key::text(text)
}

pub fn b(bytes: &[u8]) -> Key {
    Key::binary(bytes)
}

pub fn a(items: Vec<Key>) -> Key {
    Key::array(items).unwrap()
}

pub fn dec(bytes: &[u8]) -> Result<Key, DecodeError> {
    Key::decode(bytes, &Limits::default())
}

/// The same key, value for value: f64s by their bits (so -0 is not 0 here).
pub fn identical(x: &Key, y: &Key) -> bool {
    match (x.view(), y.view()) {
        (View::Number(p), View::Number(q)) | (View::Date(p), View::Date(q)) => {
            p.to_bits() == q.to_bits()
        }
        (View::String(p), View::String(q)) => p == q,
        (View::Binary(p), View::Binary(q)) => p == q,
        (View::Array(p), View::Array(q)) => {
            p.len() == q.len() && p.iter().zip(q).all(|(x, y)| identical(x, y))
        }
        _ => false,
    }
}

fn type_name(v: &View) -> &'static str {
    match v {
        View::Number(_) => "number",
        View::Date(_) => "date",
        View::String(_) => "string",
        View::Binary(_) => "binary",
        View::Array(_) => "array",
    }
}

/// "a is code unit less than b" / "byte less than": a prefix is less,
/// otherwise the first differing element decides.
fn less_than<T: Copy + PartialOrd>(a: &[T], b: &[T]) -> bool {
    let mut i = 0;
    loop {
        if i == b.len() {
            return false; // b is a prefix of a (or equal)
        }
        if i == a.len() {
            return true; // a is a proper prefix of b
        }
        if a[i] != b[i] {
            return a[i] < b[i];
        }
        i += 1;
    }
}

/// The spec's "compare two keys", one step after another.
pub fn spec_cmp(x: &Key, y: &Key) -> Ordering {
    use Ordering::*;
    let (va, vb) = (x.view(), y.view());
    let (ta, tb) = (type_name(&va), type_name(&vb));
    if ta != tb {
        if ta == "array" {
            return Greater;
        }
        if tb == "array" {
            return Less;
        }
        if ta == "binary" {
            return Greater;
        }
        if tb == "binary" {
            return Less;
        }
        if ta == "string" {
            return Greater;
        }
        if tb == "string" {
            return Less;
        }
        if ta == "date" {
            return Greater;
        }
        assert_eq!(tb, "date");
        return Less;
    }
    match (va, vb) {
        (View::Number(p), View::Number(q)) | (View::Date(p), View::Date(q)) => {
            if p > q {
                Greater
            } else if p < q {
                Less
            } else {
                Equal
            }
        }
        (View::String(p), View::String(q)) => {
            if less_than(p, q) {
                Less
            } else if less_than(q, p) {
                Greater
            } else {
                Equal
            }
        }
        (View::Binary(p), View::Binary(q)) => {
            if less_than(p, q) {
                Less
            } else if less_than(q, p) {
                Greater
            } else {
                Equal
            }
        }
        (View::Array(p), View::Array(q)) => {
            for i in 0..p.len().min(q.len()) {
                let c = spec_cmp(&p[i], &q[i]);
                if c != Equal {
                    return c;
                }
            }
            if p.len() > q.len() {
                Greater
            } else if p.len() < q.len() {
                Less
            } else {
                Equal
            }
        }
        _ => unreachable!(),
    }
}

/// splitmix64.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    pub fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.below(from.len() as u64) as usize]
    }
}

pub const NUMBERS: &[f64] = &[
    f64::NEG_INFINITY,
    f64::MIN,
    -1e300,
    -2.5,
    -1.0,
    -f64::MIN_POSITIVE,
    -5e-324,
    -0.0,
    0.0,
    5e-324,
    f64::MIN_POSITIVE,
    0.5,
    1.0,
    2.5,
    1e300,
    f64::MAX,
    f64::INFINITY,
];

pub const DATES: &[f64] = &[-8.64e15, -1e12, -1.0, -0.0, 0.0, 1.0, 1e12, 8.64e15];

/// Around each form's boundaries, and every kind of surrogate.
pub const UNITS: &[u16] = &[
    0, 1, 0x41, 0x7E, 0x7F, 0x80, 0xFF, 0x407E, 0x407F, 0xD7FF, 0xD800, 0xDBFF, 0xDC00, 0xDFFF,
    0xE000, 0xFFFE, 0xFFFF,
];

pub const BYTES: &[u8] = &[0x00, 0x01, 0x7F, 0x80, 0xFD, 0xFE, 0xFF];

/// A random key: mostly from the small pools (so equal keys and prefixes
/// are common), sometimes any double, date, code unit or byte.
pub fn random_key(r: &mut Rng, depth: usize) -> Key {
    let kinds = if depth < 4 { 6 } else { 4 };
    match r.below(kinds) {
        0 => {
            if r.below(4) == 0 {
                loop {
                    if let Ok(k) = Key::number(f64::from_bits(r.next())) {
                        return k;
                    }
                }
            }
            n(r.pick(NUMBERS))
        }
        1 => {
            if r.below(4) == 0 {
                let ms = r.below(2 * 8_640_000_000_000_000 + 1) as i64 - 8_640_000_000_000_000;
                return d(ms as f64);
            }
            d(r.pick(DATES))
        }
        2 => {
            let len = r.below(5) as usize;
            let units: Vec<u16> = (0..len)
                .map(|_| {
                    if r.below(5) == 0 {
                        r.next() as u16
                    } else {
                        r.pick(UNITS)
                    }
                })
                .collect();
            s(&units)
        }
        3 => {
            let len = r.below(5) as usize;
            let bytes: Vec<u8> = (0..len)
                .map(|_| {
                    if r.below(5) == 0 {
                        r.next() as u8
                    } else {
                        r.pick(BYTES)
                    }
                })
                .collect();
            b(&bytes)
        }
        _ => {
            let len = r.below(4) as usize;
            a((0..len).map(|_| random_key(r, depth + 1)).collect())
        }
    }
}

/// One of each edge: the ends and boundaries of every type.
pub fn edges() -> Vec<Key> {
    let mut v: Vec<Key> = NUMBERS.iter().map(|&x| n(x)).collect();
    v.extend(DATES.iter().map(|&x| d(x)));
    v.push(s(&[]));
    v.extend(UNITS.iter().map(|&u| s(&[u])));
    v.extend([
        s(&[0, 0]),
        s(&[0xD83D, 0xDE00]),
        s(&[0xFFFF, 0]),
        s(&[0xFFFF, 0xFFFF]),
    ]);
    v.push(b(&[]));
    v.extend(BYTES.iter().map(|&x| b(&[x])));
    v.extend([
        b(&[0, 0]),
        b(&[0xFF, 0]),
        b(&[0xFF, 0xFF]),
        b(&[0xFE, 0xFF]),
    ]);
    v.extend([
        a(vec![]),
        a(vec![a(vec![])]),
        a(vec![a(vec![]), a(vec![])]),
        a(vec![a(vec![a(vec![])])]),
    ]);
    v.extend([
        a(vec![n(0.0)]),
        a(vec![n(-0.0), n(0.0)]),
        a(vec![s(&[])]),
        a(vec![b(&[])]),
        a(vec![b(&[0])]),
    ]);
    v.extend([
        a(vec![n(f64::INFINITY)]),
        a(vec![d(-8.64e15)]),
        a(vec![s(&[0xDC00])]),
    ]);
    v
}

/// A heap of arrays for conversions: array `i` is `arrays[i]`.
#[derive(Default)]
pub struct TestHeap {
    pub arrays: Vec<Vec<El>>,
}

#[derive(Clone)]
pub enum El {
    Num(f64),
    Date(f64),
    Str(Vec<u16>),
    Bin(Option<Vec<u8>>),
    Arr(usize),
    Other,
    Hole,
    Throw,
}

impl TestHeap {
    /// Adds an array, returning its id.
    pub fn add(&mut self, els: Vec<El>) -> usize {
        self.arrays.push(els);
        self.arrays.len() - 1
    }
}

impl Heap for TestHeap {
    type Ref = usize;
    type Error = &'static str;

    fn length(&self, array: usize) -> Result<u64, &'static str> {
        Ok(self.arrays[array].len() as u64)
    }

    fn element(&self, array: usize, index: u64) -> Result<Option<Value<'_, usize>>, &'static str> {
        Ok(Some(match &self.arrays[array][index as usize] {
            El::Num(x) => Value::Number(*x),
            El::Date(x) => Value::Date(*x),
            El::Str(u) => Value::String(u),
            El::Bin(b) => Value::Binary(b.as_deref()),
            El::Arr(r) => Value::Array(*r),
            El::Other => Value::Other,
            El::Hole => return Ok(None),
            El::Throw => return Err("getter threw"),
        }))
    }
}
