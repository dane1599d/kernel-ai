//! IndexedDB keys (W3C Indexed Database API 3.0, "Keys" and "Key path"), their
//! order-preserving on-disk encoding and key paths, for the browser's IndexedDB
//! storage. The page is the adversary: a value that is no key, or that breaks a
//! limit, is a named error, never a panic, never unbounded work.
//!
//! * A [`Key`] is a number, a date, a string, binary or an array of keys,
//!   nested. Its [`Ord`] is the spec's "compare two keys": the type first
//!   (number < date < string < binary < array), then the value: numbers and
//!   dates numerically, strings by UTF-16 code unit, binary by unsigned byte,
//!   arrays element by element and then by length (a prefix sorts first). NaN
//!   is no key; ±Infinity are keys; -0 equals 0, so it is kept as 0. A string
//!   is UTF-16 code units, and a lone surrogate is kept as the code unit it
//!   is. A date is a Date's time value: whole milliseconds within ±8.64e15.
//!   Arrays nest at most [`MAX_DEPTH`] deep.
//! * [`convert`] is "convert a value to a key" over the caller's heap
//!   ([`Heap`]): a hole, a detached buffer and a value of any other type are
//!   invalid, and so is an array that contains itself, directly or deeper
//!   down. An array that appears twice side by side (`[a, a]`, `[a, [a]]`) is
//!   a key, as browsers make it: the spec's `seen` set is never emptied, which
//!   would refuse it, but here it holds only the arrays still being read. It
//!   is held to [`Limits`], checked as it goes: arrays nested at most
//!   `max_depth` deep, at most `max_arrays` arrays, a shared one counted each
//!   time it is met, and an encoding of at most `max_encoded` bytes, so an
//!   array claiming a length of 2^53 is refused before an element is read.
//!   Keys for a store come from here, held to the store's limits: the
//!   constructors [`Key::string`], [`Key::text`], [`Key::binary`] and
//!   [`Key::array`] are unbounded, and [`Key::encode`] takes no [`Limits`], so
//!   a key built by hand may encode to more than [`Key::decode`] takes back.
//! * [`Key::encode`] writes the order-preserving encoding: comparing two
//!   encodings as bytes (`<[u8]>::cmp`) gives the keys' order. [`Key::decode`]
//!   reads it back and takes canonical input only, one encoding per key, so
//!   whenever it accepts bytes, encoding the key gives those bytes again. A
//!   truncated encoding, bytes after the key, the forms of -0 and of NaN, a
//!   date that is not a time value, an unknown tag and a bad string or binary
//!   unit are refused ([`DecodeError`]).
//! * [`KeyPath`] is a valid key path: `""` (the value itself), an identifier,
//!   identifiers joined by `.` (`a.b.c`), or a non-empty list of those.
//!   `a..b`, `.a`, `a.` and `1a` are refused, as is the escape form `\u0061`
//!   for `a` (browsers refuse it too); see [`Path`] for the identifier rule.
//!
//! The encoding is a tag byte and a body for each key; the tags rise with the
//! type order and `0x00`, below them all, ends a string, binary or array:
//! * number `0x10` and date `0x20`: the IEEE 754 double's 8 bytes, big endian,
//!   with the sign bit flipped for a positive value and every bit flipped for
//!   a negative one, so the bytes rise with the value. -0 is written as 0.
//! * string `0x30`: each code unit `u` in one form, then `0x00`: `u + 1` for
//!   0 to 0x7E; two bytes `0x80 | v >> 8`, `v & 0xFF` with `v = u - 0x7F` up to
//!   0x407E; `0xC0` and `u - 0x407F` in two bytes above. Each form starts where
//!   the last ends, so no code unit has two forms.
//! * binary `0x40`: each byte up to 0xFD as itself plus 1, 0xFE as `FF 00` and
//!   0xFF as `FF 01`; then `0x00`.
//! * array `0x50`: the elements' encodings, then `0x00`.
//!
//! Not here: key ranges, multiEntry index keys, extracting a key from a value
//! by its key path, records, and the store's files.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod codec;
mod convert;
mod ident;
mod ident_table;
mod key;
mod keypath;
#[cfg(test)]
mod tests;

pub use convert::{ConvertError, Heap, Value, convert};
pub use key::{Key, Kind, MAX_TIME, View};
pub use keypath::{KeyPath, Path, PathError};

/// Arrays nested in one key, at most; no limit can raise it.
pub const MAX_DEPTH: usize = 64;

/// Ceilings for [`convert`] and [`Key::decode`]; the defaults suit any key a
/// page has reason to make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Arrays nested in one another (a key that is not an array is 0 deep, an
    /// array of numbers 1); above [`MAX_DEPTH`] it counts as [`MAX_DEPTH`].
    pub max_depth: usize,
    /// Arrays in one key, nested ones included, a shared one counted each
    /// time [`convert`] meets it: `[a, a]` is three. So a heap of arrays that
    /// share one below at every level stops here.
    pub max_arrays: usize,
    /// Bytes of the key's encoding.
    pub max_encoded: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_depth: MAX_DEPTH,
            max_arrays: 10_000,
            max_encoded: 1 << 20,
        }
    }
}

impl Limits {
    pub(crate) fn depth(&self) -> usize {
        self.max_depth.min(MAX_DEPTH)
    }
}

/// Why a value is no key (the spec's "invalid"), or one past a limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyError {
    /// A number or date that is NaN.
    NaN,
    /// A date that is not a time value: not whole, or past ±8.64e15 ms.
    NotATime,
    /// Arrays nested deeper than the limit.
    TooDeep,
    /// More arrays than [`Limits::max_arrays`], each counted every time it is
    /// met.
    TooManyArrays,
    /// An encoding past [`Limits::max_encoded`].
    TooLarge,
    /// An array met again while it is still being read: it contains itself,
    /// directly or deeper down.
    Repeated,
    /// An array index with no own property.
    Hole,
    /// A buffer whose bytes are detached.
    Detached,
    /// A value of a type no key has (an object, a boolean, null...).
    NotAKey,
}

/// Why bytes are not the canonical encoding of a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    /// More bytes than [`Limits::max_encoded`]; nothing was read.
    TooLarge,
    /// The bytes end inside the key.
    Truncated,
    /// Bytes after the key's end.
    Trailing,
    /// A byte where a key's tag belongs that is none.
    BadTag,
    /// A string or binary unit that no code unit or byte is written as.
    BadUnit,
    /// A number or date that is NaN.
    NaN,
    /// A second form of a key: -0, which is written as 0.
    NotCanonical,
    /// A date that is not a time value.
    NotATime,
    /// Arrays nested deeper than the limit.
    TooDeep,
}
