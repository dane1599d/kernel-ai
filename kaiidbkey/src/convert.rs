//! "Convert a value to a key" over the caller's heap.

use alloc::vec::Vec;

use crate::codec::{DOUBLE_LEN, binary_len, string_len};
use crate::{Key, KeyError, Limits};

/// A value as the caller's heap holds it: the cases the spec tells apart.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value<'a, R> {
    Number(f64),
    /// A Date, by its time value (NaN for an invalid Date).
    Date(f64),
    /// A string's UTF-16 code units.
    String(&'a [u16]),
    /// A buffer source's bytes; `None` when its buffer is detached.
    Binary(Option<&'a [u8]>),
    /// An Array exotic object, by its identity: the same array is the same
    /// `R` wherever it is met.
    Array(R),
    /// Any other value: an object, a boolean, null, undefined, a symbol...
    Other,
}

/// The caller's heap, read during a conversion. An error is an exception
/// (a getter that threw) and ends the conversion as it is.
pub trait Heap {
    type Ref: Copy + Ord;
    type Error;
    /// The array's `length`, after ToLength.
    fn length(&self, array: Self::Ref) -> Result<u64, Self::Error>;
    /// The element at `index`, or `None` when the array has no own property
    /// there (a hole).
    fn element(
        &self,
        array: Self::Ref,
        index: u64,
    ) -> Result<Option<Value<'_, Self::Ref>>, Self::Error>;
}

/// Why a conversion gave no key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConvertError<E> {
    /// The value is no key (the spec's "invalid"), or one past a limit.
    Invalid(KeyError),
    /// The heap threw; the exception goes on to the page.
    Thrown(E),
}

impl<E> From<KeyError> for ConvertError<E> {
    fn from(e: KeyError) -> Self {
        ConvertError::Invalid(e)
    }
}

/// The spec's "convert a value to a key", under `limits`: the first problem
/// met ends it. An array is read element by element each time it is met. One
/// met again while it is still being read contains itself and is invalid; one
/// met again after it was read (`[a, a]`, `[a, [a]]`) is read again, as
/// browsers do, where the spec's `seen` set, never emptied, would refuse it.
pub fn convert<H: Heap>(
    heap: &H,
    value: Value<'_, H::Ref>,
    limits: &Limits,
) -> Result<Key, ConvertError<H::Error>> {
    let mut c = Converter {
        heap,
        open: Vec::new(),
        arrays: 0,
        size: 0,
        limits: *limits,
        max_depth: limits.depth(),
    };
    c.value(value, 0)
}

struct Converter<'h, H: Heap> {
    heap: &'h H,
    /// The arrays being read, outermost first: at most `max_depth`.
    open: Vec<H::Ref>,
    /// Arrays met so far, a shared one each time it is met.
    arrays: usize,
    /// Bytes the key's encoding has so far.
    size: usize,
    limits: Limits,
    max_depth: usize,
}

impl<H: Heap> Converter<'_, H> {
    /// Counts `n` more bytes of encoding against the limit.
    fn grow(&mut self, n: usize) -> Result<(), KeyError> {
        self.size = self.size.saturating_add(n);
        if self.size > self.limits.max_encoded {
            return Err(KeyError::TooLarge);
        }
        Ok(())
    }

    /// `value`, enclosed by `depth` arrays.
    fn value(
        &mut self,
        value: Value<'_, H::Ref>,
        depth: usize,
    ) -> Result<Key, ConvertError<H::Error>> {
        Ok(match value {
            Value::Number(x) => {
                let k = Key::number(x)?;
                self.grow(DOUBLE_LEN)?;
                k
            }
            Value::Date(ms) => {
                let k = Key::date(ms)?;
                self.grow(DOUBLE_LEN)?;
                k
            }
            Value::String(s) => {
                self.grow(string_len(s))?;
                Key::string(s)
            }
            Value::Binary(None) => return Err(KeyError::Detached.into()),
            Value::Binary(Some(b)) => {
                self.grow(binary_len(b))?;
                Key::binary(b)
            }
            Value::Array(r) => self.array(r, depth + 1)?,
            Value::Other => return Err(KeyError::NotAKey.into()),
        })
    }

    /// The array `r`, which is `depth` arrays deep.
    fn array(&mut self, r: H::Ref, depth: usize) -> Result<Key, ConvertError<H::Error>> {
        // Among its own ancestors: it contains itself.
        if self.open.contains(&r) {
            return Err(KeyError::Repeated.into());
        }
        if depth > self.max_depth {
            return Err(KeyError::TooDeep.into());
        }
        // Every array met counts, so a shared array that doubles at every
        // level stops here rather than after 2^depth reads.
        if self.arrays >= self.limits.max_arrays {
            return Err(KeyError::TooManyArrays.into());
        }
        self.arrays += 1;
        let heap = self.heap;
        let len = heap.length(r).map_err(ConvertError::Thrown)?;
        self.grow(2)?;
        // Every element is at least 2 bytes, so a length that cannot fit is
        // refused before an element is read.
        let room = (self.limits.max_encoded - self.size) / 2;
        if len > room as u64 {
            return Err(KeyError::TooLarge.into());
        }
        self.open.push(r);
        let mut items = Vec::new();
        for i in 0..len {
            let v = heap.element(r, i).map_err(ConvertError::Thrown)?;
            let v = v.ok_or(KeyError::Hole)?;
            items.push(self.value(v, depth)?);
        }
        self.open.pop();
        Ok(Key::array(items)?)
    }
}
