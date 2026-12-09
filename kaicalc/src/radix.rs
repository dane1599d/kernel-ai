//! Programmer mode: whole numbers of a fixed width in hex, decimal, octal or
//! binary, signed (two's complement) or unsigned, and the bitwise and
//! integer operations on them. It sits beside the exact-decimal engine and
//! shares nothing with it: a [`Word`] is a width, a signedness and the bits.
//!
//! Entry is checked, never wrapped: a value past the width is an error
//! (`256` in an unsigned byte, `-129` or `128` in a signed one, `1FF` in
//! either). A hex, octal or binary entry is a bit pattern, so in a signed
//! byte `FF` is `-1`; a decimal entry is the number. Arithmetic is checked by
//! default (`add` and the like say [`Error::Overflow`]), with `wrapping_`
//! variants as a hardware register does it; the bitwise operations, shifts
//! and rotates cannot overflow. `/` truncates toward zero and `%` is the
//! remainder, taking the dividend's sign (`-7 % 3` is `-1`), as C and Rust do.
//!
//! Every function is total: an input gives a value or an [`Error`], and
//! nothing panics. Text over [`MAX_INPUT`] bytes is refused unread.

use alloc::string::String;
use alloc::vec::Vec;

/// The longest entry, in bytes (a 64-bit binary number with its groups and a
/// prefix is under 100).
pub const MAX_INPUT: usize = 256;

/// Why an entry or an operation was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// More than [`MAX_INPUT`] bytes.
    TooLong,
    /// No digits: empty, a sign or a prefix alone (`0x`).
    NoDigits,
    /// A character that is not a digit of the radix (or a stray sign or
    /// grouping mark).
    BadDigit(char),
    /// A value past the width.
    TooBig,
    /// A negative value for an unsigned width.
    Negative,
    /// An operation whose answer does not fit the width (`MIN / -1`, `MIN`
    /// negated, a sum past the top).
    Overflow,
    /// A divide or a remainder by zero.
    DivideByZero,
    /// A negative shift or rotate count.
    NegativeShift,
    /// A shift of the width or more (a shift of 64 on 64 bits).
    ShiftTooFar,
    /// Two words of different widths or signedness.
    Mismatch,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Error::TooLong => "the entry is too long",
            Error::NoDigits => "no digits",
            Error::BadDigit(_) => "not a digit of this base",
            Error::TooBig => "the value does not fit the width",
            Error::Negative => "a negative value in an unsigned width",
            Error::Overflow => "the result does not fit the width",
            Error::DivideByZero => "divide by zero",
            Error::NegativeShift => "a negative shift",
            Error::ShiftTooFar => "a shift of the width or more",
            Error::Mismatch => "words of different widths or signedness",
        })
    }
}

/// A number base.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Radix {
    Bin,
    Oct,
    Dec,
    Hex,
}

impl Radix {
    pub const fn base(self) -> u32 {
        match self {
            Radix::Bin => 2,
            Radix::Oct => 8,
            Radix::Dec => 10,
            Radix::Hex => 16,
        }
    }
}

/// A word's width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Width {
    W8,
    W16,
    W32,
    W64,
}

impl Width {
    pub const fn bits(self) -> u32 {
        match self {
            Width::W8 => 8,
            Width::W16 => 16,
            Width::W32 => 32,
            Width::W64 => 64,
        }
    }

    const fn mask(self) -> u64 {
        match self {
            Width::W64 => u64::MAX,
            w => (1u64 << w.bits()) - 1,
        }
    }
}

/// A width and whether it is signed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mode {
    pub width: Width,
    pub signed: bool,
}

impl Mode {
    pub const fn new(width: Width, signed: bool) -> Mode {
        Mode { width, signed }
    }

    /// The least value, as a number.
    pub const fn min(self) -> i128 {
        if self.signed {
            -(1i128 << (self.width.bits() - 1))
        } else {
            0
        }
    }

    /// The greatest value, as a number.
    pub const fn max(self) -> i128 {
        if self.signed {
            (1i128 << (self.width.bits() - 1)) - 1
        } else {
            (1i128 << self.width.bits()) - 1
        }
    }
}

/// A whole number of a [`Mode`], kept as its bits (the low `width` bits of
/// the two's complement form).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Word {
    mode: Mode,
    bits: u64,
}

impl Word {
    /// The number `value`, or [`Error::TooBig`] / [`Error::Negative`].
    pub fn new(mode: Mode, value: i128) -> Result<Word, Error> {
        if value < 0 && !mode.signed {
            return Err(Error::Negative);
        }
        if value < mode.min() || value > mode.max() {
            return Err(Error::TooBig);
        }
        Ok(Word {
            mode,
            bits: value as u64 & mode.width.mask(),
        })
    }

    /// A bit pattern, which must fit the width.
    pub fn from_bits(mode: Mode, bits: u64) -> Result<Word, Error> {
        if bits & !mode.width.mask() != 0 {
            return Err(Error::TooBig);
        }
        Ok(Word { mode, bits })
    }

    pub const fn zero(mode: Mode) -> Word {
        Word { mode, bits: 0 }
    }

    pub const fn mode(&self) -> Mode {
        self.mode
    }

    /// The bits, in the low `width` bits.
    pub const fn bits(&self) -> u64 {
        self.bits
    }

    /// The number: sign-extended for a signed mode.
    pub const fn value(&self) -> i128 {
        let b = self.mode.width.bits();
        if self.mode.signed && self.bits >> (b - 1) & 1 == 1 {
            self.bits as i128 - (1i128 << b)
        } else {
            self.bits as i128
        }
    }

    /// Reads `text` in `radix`. A hex, octal or binary entry may start with
    /// `0x`, `0o` or `0b`; spaces and `_` (and `,` in decimal) group digits
    /// and are skipped; a decimal entry may start with `-`.
    pub fn parse(text: &str, radix: Radix, mode: Mode) -> Result<Word, Error> {
        if text.len() > MAX_INPUT {
            return Err(Error::TooLong);
        }
        let mut s = text.trim_matches(' ');
        let mut negative = false;
        if radix == Radix::Dec
            && let Some(rest) = s.strip_prefix('-')
        {
            negative = true;
            s = rest.trim_start_matches(' ');
        }
        let prefix = match radix {
            Radix::Hex => Some('x'),
            Radix::Oct => Some('o'),
            Radix::Bin => Some('b'),
            Radix::Dec => None,
        };
        if let Some(p) = prefix {
            let mut chars = s.chars();
            if chars.next() == Some('0') && chars.next().is_some_and(|c| c.eq_ignore_ascii_case(&p))
            {
                s = &s[2..];
            }
        }
        let base = radix.base();
        let (mut acc, mut digits, mut big) = (0u128, 0usize, false);
        for c in s.chars() {
            if c == '_' || c == ' ' || (c == ',' && radix == Radix::Dec) {
                continue;
            }
            let d = c.to_digit(base).ok_or(Error::BadDigit(c))?;
            digits += 1;
            match acc
                .checked_mul(u128::from(base))
                .and_then(|a| a.checked_add(u128::from(d)))
            {
                Some(a) if !big => acc = a,
                _ => big = true,
            }
        }
        if digits == 0 {
            return Err(Error::NoDigits);
        }
        if big {
            return Err(Error::TooBig);
        }
        if radix == Radix::Dec {
            if negative && !mode.signed {
                return if acc == 0 {
                    Ok(Word::zero(mode))
                } else {
                    Err(Error::Negative)
                };
            }
            // Past i128: acc is under 2^127 here only when it fits.
            let v = i128::try_from(acc).map_err(|_| Error::TooBig)?;
            return Word::new(mode, if negative { -v } else { v });
        }
        let bits = u64::try_from(acc).map_err(|_| Error::TooBig)?;
        Word::from_bits(mode, bits)
    }

    /// The word written in `radix`: decimal as the number (a signed word
    /// with its `-`), the others as the bits, hex in capitals, without a
    /// prefix or leading zeros. `group` puts a space every 4 digits of hex
    /// and binary and every 3 of octal, and a comma every 3 of decimal.
    pub fn format(&self, radix: Radix, group: bool) -> String {
        use alloc::format;
        let (text, sign) = match radix {
            Radix::Dec => {
                let v = self.value();
                (format!("{}", v.unsigned_abs()), v < 0)
            }
            Radix::Hex => (format!("{:X}", self.bits), false),
            Radix::Oct => (format!("{:o}", self.bits), false),
            Radix::Bin => (format!("{:b}", self.bits), false),
        };
        let (every, mark) = match radix {
            Radix::Dec => (3, ','),
            Radix::Oct => (3, ' '),
            Radix::Hex | Radix::Bin => (4, ' '),
        };
        let mut out = String::new();
        if sign {
            out.push('-');
        }
        if !group {
            out.push_str(&text);
            return out;
        }
        let n = text.len();
        for (i, c) in text.chars().enumerate() {
            if i > 0 && (n - i) % every == 0 {
                out.push(mark);
            }
            out.push(c);
        }
        out
    }

    fn same(&self, other: &Word) -> Result<(), Error> {
        if self.mode == other.mode {
            Ok(())
        } else {
            Err(Error::Mismatch)
        }
    }

    fn with(&self, bits: u64) -> Word {
        Word {
            mode: self.mode,
            bits: bits & self.mode.width.mask(),
        }
    }

    pub fn and(&self, o: &Word) -> Result<Word, Error> {
        self.same(o)?;
        Ok(self.with(self.bits & o.bits))
    }

    pub fn or(&self, o: &Word) -> Result<Word, Error> {
        self.same(o)?;
        Ok(self.with(self.bits | o.bits))
    }

    pub fn xor(&self, o: &Word) -> Result<Word, Error> {
        self.same(o)?;
        Ok(self.with(self.bits ^ o.bits))
    }

    /// Every bit flipped, within the width.
    pub fn not(&self) -> Word {
        self.with(!self.bits)
    }

    fn count(&self, n: i64) -> Result<u32, Error> {
        if n < 0 {
            Err(Error::NegativeShift)
        } else if n >= i64::from(self.mode.width.bits()) {
            Err(Error::ShiftTooFar)
        } else {
            Ok(n as u32)
        }
    }

    /// Shifted left by `n` bits, 0 to width - 1, the bits shifted out lost
    /// (so a signed word can change sign, as in hardware).
    pub fn shl(&self, n: i64) -> Result<Word, Error> {
        Ok(self.with(self.bits << self.count(n)?))
    }

    /// Shifted right by `n` bits, 0 to width - 1: copying the sign in for a
    /// signed word (an arithmetic shift), zeros for an unsigned one.
    pub fn shr(&self, n: i64) -> Result<Word, Error> {
        let n = self.count(n)?;
        if self.mode.signed {
            Ok(self.with((self.value() >> n) as u64))
        } else {
            Ok(self.with(self.bits >> n))
        }
    }

    /// Shifted right with zeros in, signed or not.
    pub fn shr_logical(&self, n: i64) -> Result<Word, Error> {
        Ok(self.with(self.bits >> self.count(n)?))
    }

    /// Rotated left by `n` bits. A count is any non-negative number and is
    /// taken modulo the width (a rotate by the width is the word itself).
    pub fn rotl(&self, n: i64) -> Result<Word, Error> {
        let b = self.mode.width.bits();
        if n < 0 {
            return Err(Error::NegativeShift);
        }
        let n = (n % i64::from(b)) as u32;
        if n == 0 {
            return Ok(*self);
        }
        Ok(self.with(self.bits << n | self.bits >> (b - n)))
    }

    pub fn rotr(&self, n: i64) -> Result<Word, Error> {
        let b = i64::from(self.mode.width.bits());
        if n < 0 {
            return Err(Error::NegativeShift);
        }
        self.rotl((b - n % b) % b)
    }

    fn checked(&self, value: i128) -> Result<Word, Error> {
        Word::new(self.mode, value).map_err(|_| Error::Overflow)
    }

    /// The sum, or [`Error::Overflow`] when it does not fit.
    pub fn add(&self, o: &Word) -> Result<Word, Error> {
        self.same(o)?;
        self.checked(self.value().checked_add(o.value()).ok_or(Error::Overflow)?)
    }

    pub fn sub(&self, o: &Word) -> Result<Word, Error> {
        self.same(o)?;
        self.checked(self.value().checked_sub(o.value()).ok_or(Error::Overflow)?)
    }

    pub fn mul(&self, o: &Word) -> Result<Word, Error> {
        self.same(o)?;
        self.checked(self.value().checked_mul(o.value()).ok_or(Error::Overflow)?)
    }

    pub fn wrapping_add(&self, o: &Word) -> Result<Word, Error> {
        self.same(o)?;
        Ok(self.with(self.bits.wrapping_add(o.bits)))
    }

    pub fn wrapping_sub(&self, o: &Word) -> Result<Word, Error> {
        self.same(o)?;
        Ok(self.with(self.bits.wrapping_sub(o.bits)))
    }

    pub fn wrapping_mul(&self, o: &Word) -> Result<Word, Error> {
        self.same(o)?;
        Ok(self.with(self.bits.wrapping_mul(o.bits)))
    }

    /// Minus the word: the least signed value is [`Error::Overflow`], and a
    /// non-zero unsigned one is [`Error::Negative`].
    pub fn neg(&self) -> Result<Word, Error> {
        let v = self.value();
        if v != 0 && !self.mode.signed {
            return Err(Error::Negative);
        }
        self.checked(-v)
    }

    /// The quotient, truncated toward zero. Dividing by zero is
    /// [`Error::DivideByZero`] and the least signed value by -1 is
    /// [`Error::Overflow`].
    pub fn div(&self, o: &Word) -> Result<Word, Error> {
        self.same(o)?;
        if o.bits == 0 {
            return Err(Error::DivideByZero);
        }
        self.checked(self.value() / o.value())
    }

    /// The remainder of [`div`](Self::div), with the dividend's sign. By
    /// zero is [`Error::DivideByZero`]; the least signed value by -1 is 0,
    /// which is what the arithmetic says (the hardware instruction traps).
    pub fn rem(&self, o: &Word) -> Result<Word, Error> {
        self.same(o)?;
        if o.bits == 0 {
            return Err(Error::DivideByZero);
        }
        self.checked(self.value() % o.value())
    }

    /// The same number in another mode: [`Error::TooBig`] or
    /// [`Error::Negative`] when it does not fit, never wrapped.
    pub fn convert(&self, mode: Mode) -> Result<Word, Error> {
        Word::new(mode, self.value())
    }

    /// The set bits' positions, low to high (for a bit-toggling display).
    pub fn set_bits(&self) -> Vec<u32> {
        (0..self.mode.width.bits())
            .filter(|i| self.bits >> i & 1 == 1)
            .collect()
    }
}
