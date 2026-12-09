//! The key and the spec's order.

use alloc::vec::Vec;
use core::cmp::Ordering;

use crate::{KeyError, MAX_DEPTH};

/// The largest time value a Date holds, in ms either side of the epoch
/// (ECMAScript's TimeClip).
pub const MAX_TIME: f64 = 8.64e15;

/// A key's type, in the spec's order: each sorts before the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Number,
    Date,
    String,
    Binary,
    Array,
}

/// A look at a key's value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum View<'a> {
    Number(f64),
    /// Milliseconds since the epoch, whole.
    Date(f64),
    /// UTF-16 code units, unpaired surrogates as they came.
    String(&'a [u16]),
    Binary(&'a [u8]),
    Array(&'a [Key]),
}

/// An IndexedDB key. Made only by the checked constructors, [`crate::convert`]
/// and [`Key::decode`], so it is never NaN or -0, a date is a time value and
/// arrays nest at most [`MAX_DEPTH`] deep.
///
/// Only `convert` and `decode` hold a key to [`crate::Limits`]. A key for a
/// store comes from `convert`: [`Key::string`], [`Key::text`], [`Key::binary`]
/// and [`Key::array`] take any length and any number of arrays, so a key they
/// build may encode to more than `decode` takes back.
#[derive(Debug, Clone)]
pub struct Key(pub(crate) Repr);

#[derive(Debug, Clone)]
pub(crate) enum Repr {
    Number(f64),
    Date(f64),
    String(Vec<u16>),
    Binary(Vec<u8>),
    /// The elements, and the depth: 1 for an array holding no array.
    Array(Vec<Key>, u8),
}

/// -0 is the same key as 0; keep one of them.
fn unsigned_zero(x: f64) -> f64 {
    if x == 0.0 { 0.0 } else { x }
}

/// A Date's time value: whole and within ±8.64e15 (NaN is not).
pub(crate) fn is_time(ms: f64) -> bool {
    // Within the range the cast is exact for whole values and cuts others.
    ms.abs() <= MAX_TIME && (ms as i64) as f64 == ms
}

impl Key {
    /// A number key; NaN is none. -0 becomes 0.
    pub fn number(x: f64) -> Result<Key, KeyError> {
        if x.is_nan() {
            return Err(KeyError::NaN);
        }
        Ok(Key(Repr::Number(unsigned_zero(x))))
    }

    /// A date key from a Date's time value; NaN (an invalid Date) is none,
    /// and so is a value no Date holds.
    pub fn date(ms: f64) -> Result<Key, KeyError> {
        if ms.is_nan() {
            return Err(KeyError::NaN);
        }
        if !is_time(ms) {
            return Err(KeyError::NotATime);
        }
        Ok(Key(Repr::Date(unsigned_zero(ms))))
    }

    /// A string key from UTF-16 code units, lone surrogates included.
    pub fn string(units: &[u16]) -> Key {
        Key(Repr::String(units.to_vec()))
    }

    /// A string key from Rust text.
    pub fn text(s: &str) -> Key {
        Key(Repr::String(s.encode_utf16().collect()))
    }

    /// A binary key: the bytes of a buffer source.
    pub fn binary(bytes: &[u8]) -> Key {
        Key(Repr::Binary(bytes.to_vec()))
    }

    /// An array key; nested past [`MAX_DEPTH`] is [`KeyError::TooDeep`].
    pub fn array(items: Vec<Key>) -> Result<Key, KeyError> {
        let depth = 1 + items.iter().map(Key::depth).max().unwrap_or(0);
        if depth > MAX_DEPTH {
            return Err(KeyError::TooDeep);
        }
        Ok(Key(Repr::Array(items, depth as u8)))
    }

    pub fn kind(&self) -> Kind {
        match self.0 {
            Repr::Number(_) => Kind::Number,
            Repr::Date(_) => Kind::Date,
            Repr::String(_) => Kind::String,
            Repr::Binary(_) => Kind::Binary,
            Repr::Array(..) => Kind::Array,
        }
    }

    pub fn view(&self) -> View<'_> {
        match &self.0 {
            Repr::Number(x) => View::Number(*x),
            Repr::Date(x) => View::Date(*x),
            Repr::String(s) => View::String(s),
            Repr::Binary(b) => View::Binary(b),
            Repr::Array(a, _) => View::Array(a),
        }
    }

    /// Arrays nested in this key: 0 for a key that is not an array.
    pub fn depth(&self) -> usize {
        match self.0 {
            Repr::Array(_, d) => usize::from(d),
            _ => 0,
        }
    }
}

/// The spec's "compare two keys".
impl Ord for Key {
    fn cmp(&self, other: &Key) -> Ordering {
        match (&self.0, &other.0) {
            // Never NaN and never -0, so the total order is the numeric one.
            (Repr::Number(a), Repr::Number(b)) | (Repr::Date(a), Repr::Date(b)) => a.total_cmp(b),
            (Repr::String(a), Repr::String(b)) => a.cmp(b),
            (Repr::Binary(a), Repr::Binary(b)) => a.cmp(b),
            // Element by element, then the shorter first.
            (Repr::Array(a, _), Repr::Array(b, _)) => a.iter().cmp(b.iter()),
            _ => self.kind().cmp(&other.kind()),
        }
    }
}

impl PartialOrd for Key {
    fn partial_cmp(&self, other: &Key) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Equal keys compare equal: one record in a store.
impl PartialEq for Key {
    fn eq(&self, other: &Key) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Key {}
