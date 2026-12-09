//! The order-preserving encoding and its canonical decoder (the forms are in
//! the crate's documentation).

use alloc::vec::Vec;

use crate::key::{Repr, is_time};
use crate::{DecodeError, Key, Limits};

const END: u8 = 0x00;
const NUMBER: u8 = 0x10;
const DATE: u8 = 0x20;
const STRING: u8 = 0x30;
const BINARY: u8 = 0x40;
const ARRAY: u8 = 0x50;

const SIGN: u64 = 1 << 63;
/// The first code unit of the two-byte form, and of the three-byte form.
const TWO: u16 = 0x7F;
const THREE: u16 = 0x407F;
/// The first byte written as `FF xx`.
const ESCAPED: u8 = 0xFE;

/// Bytes of one code unit's form.
pub(crate) fn unit_len(u: u16) -> usize {
    if u < TWO {
        1
    } else if u < THREE {
        2
    } else {
        3
    }
}

/// Bytes of a string key's encoding: tag, units and end.
pub(crate) fn string_len(s: &[u16]) -> usize {
    2 + s.iter().map(|&u| unit_len(u)).sum::<usize>()
}

/// Bytes of a binary key's encoding: tag, bytes and end.
pub(crate) fn binary_len(b: &[u8]) -> usize {
    2 + b.len() + b.iter().filter(|&&x| x >= ESCAPED).count()
}

/// Bytes of a number's or date's encoding.
pub(crate) const DOUBLE_LEN: usize = 9;

fn double(x: f64) -> [u8; 8] {
    let bits = x.to_bits();
    let e = if bits & SIGN == 0 { bits | SIGN } else { !bits };
    e.to_be_bytes()
}

fn undouble(e: u64) -> Result<f64, DecodeError> {
    let bits = if e & SIGN != 0 { e & !SIGN } else { !e };
    let x = f64::from_bits(bits);
    if x.is_nan() {
        Err(DecodeError::NaN)
    } else if bits == SIGN {
        // -0: the same key as 0, which has the one form.
        Err(DecodeError::NotCanonical)
    } else {
        Ok(x)
    }
}

impl Key {
    /// Bytes of [`Key::encode`]'s output.
    pub fn encoded_len(&self) -> usize {
        match &self.0 {
            Repr::Number(_) | Repr::Date(_) => DOUBLE_LEN,
            Repr::String(s) => string_len(s),
            Repr::Binary(b) => binary_len(b),
            Repr::Array(a, _) => 2 + a.iter().map(Key::encoded_len).sum::<usize>(),
        }
    }

    /// The order-preserving encoding, in one allocation of exactly its size.
    /// It takes no [`Limits`]: a key from [`crate::convert`] is within the
    /// ones it was converted under, and `decode` under those takes it back.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.encoded_len());
        self.encode_into(&mut out);
        out
    }

    /// Appends the encoding to `out`.
    pub fn encode_into(&self, out: &mut Vec<u8>) {
        match &self.0 {
            Repr::Number(x) => {
                out.push(NUMBER);
                out.extend_from_slice(&double(*x));
            }
            Repr::Date(x) => {
                out.push(DATE);
                out.extend_from_slice(&double(*x));
            }
            Repr::String(s) => {
                out.push(STRING);
                for &u in s {
                    if u < TWO {
                        out.push(u as u8 + 1);
                    } else if u < THREE {
                        let v = u - TWO;
                        out.extend_from_slice(&[0x80 | (v >> 8) as u8, v as u8]);
                    } else {
                        let v = u - THREE;
                        out.extend_from_slice(&[0xC0, (v >> 8) as u8, v as u8]);
                    }
                }
                out.push(END);
            }
            Repr::Binary(b) => {
                out.push(BINARY);
                for &x in b {
                    if x < ESCAPED {
                        out.push(x + 1);
                    } else {
                        out.extend_from_slice(&[0xFF, x - ESCAPED]);
                    }
                }
                out.push(END);
            }
            Repr::Array(a, _) => {
                out.push(ARRAY);
                for k in a {
                    k.encode_into(out);
                }
                out.push(END);
            }
        }
    }

    /// Reads one key that fills `bytes` exactly, taking canonical encodings
    /// only: when this accepts `bytes`, `encode` of the key is `bytes`.
    pub fn decode(bytes: &[u8], limits: &Limits) -> Result<Key, DecodeError> {
        if bytes.len() > limits.max_encoded {
            return Err(DecodeError::TooLarge);
        }
        let mut r = Reader {
            b: bytes,
            at: 0,
            max_depth: limits.depth(),
        };
        let key = r.key(0)?;
        if r.at != bytes.len() {
            return Err(DecodeError::Trailing);
        }
        Ok(key)
    }
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
    max_depth: usize,
}

impl Reader<'_> {
    fn byte(&mut self) -> Result<u8, DecodeError> {
        let b = *self.b.get(self.at).ok_or(DecodeError::Truncated)?;
        self.at += 1;
        Ok(b)
    }

    fn double(&mut self) -> Result<f64, DecodeError> {
        let end = self.at + 8;
        let mut e = [0; 8];
        e.copy_from_slice(self.b.get(self.at..end).ok_or(DecodeError::Truncated)?);
        self.at = end;
        undouble(u64::from_be_bytes(e))
    }

    /// One key whose tag is next; `depth` arrays enclose it.
    fn key(&mut self, depth: usize) -> Result<Key, DecodeError> {
        let repr = match self.byte()? {
            NUMBER => Repr::Number(self.double()?),
            DATE => {
                let x = self.double()?;
                if !is_time(x) {
                    return Err(DecodeError::NotATime);
                }
                Repr::Date(x)
            }
            STRING => Repr::String(self.string()?),
            BINARY => Repr::Binary(self.binary()?),
            ARRAY => {
                if depth >= self.max_depth {
                    return Err(DecodeError::TooDeep);
                }
                let mut items = Vec::new();
                let mut inner = 0;
                loop {
                    if *self.b.get(self.at).ok_or(DecodeError::Truncated)? == END {
                        self.at += 1;
                        break;
                    }
                    let k = self.key(depth + 1)?;
                    inner = inner.max(k.depth());
                    items.push(k);
                }
                // At most `max_depth`, which is at most MAX_DEPTH (64).
                Repr::Array(items, (inner + 1) as u8)
            }
            _ => return Err(DecodeError::BadTag),
        };
        Ok(Key(repr))
    }

    /// A string's units: checked and counted first, so one allocation.
    fn string(&mut self) -> Result<Vec<u16>, DecodeError> {
        let start = self.at;
        let mut n = 0;
        while self.unit()?.is_some() {
            n += 1;
        }
        let end = self.at;
        self.at = start;
        let mut s = Vec::with_capacity(n);
        while let Some(u) = self.unit()? {
            s.push(u);
        }
        debug_assert_eq!(self.at, end);
        Ok(s)
    }

    /// The next code unit, or `None` at the string's end.
    fn unit(&mut self) -> Result<Option<u16>, DecodeError> {
        let b = self.byte()?;
        Ok(Some(match b {
            END => return Ok(None),
            0x01..=0x7F => u16::from(b) - 1,
            0x80..=0xBF => {
                let lo = self.byte()?;
                ((u16::from(b & 0x3F) << 8) | u16::from(lo)) + TWO
            }
            0xC0 => {
                let v = (u16::from(self.byte()?) << 8) | u16::from(self.byte()?);
                if v > u16::MAX - THREE {
                    return Err(DecodeError::BadUnit);
                }
                v + THREE
            }
            _ => return Err(DecodeError::BadUnit),
        }))
    }

    /// Binary bytes: checked and counted first, so one allocation.
    fn binary(&mut self) -> Result<Vec<u8>, DecodeError> {
        let start = self.at;
        let mut n = 0;
        while self.octet()?.is_some() {
            n += 1;
        }
        self.at = start;
        let mut v = Vec::with_capacity(n);
        while let Some(x) = self.octet()? {
            v.push(x);
        }
        Ok(v)
    }

    /// The next byte of a binary key, or `None` at its end.
    fn octet(&mut self) -> Result<Option<u8>, DecodeError> {
        match self.byte()? {
            END => Ok(None),
            0xFF => match self.byte()? {
                n @ (0 | 1) => Ok(Some(ESCAPED + n)),
                _ => Err(DecodeError::BadUnit),
            },
            b => Ok(Some(b - 1)),
        }
    }
}
