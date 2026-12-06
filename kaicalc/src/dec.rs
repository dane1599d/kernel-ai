//! `Dec`: an exact decimal, `mag * 10^exp`, kept to at most `WORK` significant
//! digits. Add, subtract and multiply are exact until a result outgrows that;
//! then it is rounded, half away from zero. Divide and square root are
//! rounded the same way. Every operation spends from a work meter first.

use crate::Error;
use crate::nat::{self, Nat};
use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Ordering;
use core::fmt;

/// Significant digits kept in every value. A result is shown in at most
/// `MAX_PRECISION` of them; the rest are guard digits.
pub const WORK: usize = 128;
/// The most digits a result is shown in.
pub const MAX_PRECISION: usize = 100;
/// The range a power's intermediates may reach before the answer is checked
/// against `MAX_EXP`: `x^99999` of a value near `10^±10000` stays inside.
const WIDE_EXP: i32 = 1_500_000_000;
/// The largest decimal exponent a value may have; past it is `Overflow`. A
/// value below the smallest is zero.
pub const MAX_EXP: i32 = 10_000;
/// The largest whole exponent `^` takes.
pub const MAX_POW: u64 = 99_999;

/// The work meter: one unit is about one digit-by-digit step.
pub(crate) struct Ctx {
    pub work: u64,
    pub limit: u64,
}

impl Ctx {
    pub(crate) fn spend(&mut self, units: usize) -> Result<(), Error> {
        self.work = self.work.saturating_add(units as u64);
        if self.work > self.limit {
            return Err(Error::TooMuchWork);
        }
        Ok(())
    }
}

/// A decimal number. Always canonical (no low zero digits in the magnitude,
/// zero has no sign), so `==` is value equality.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Dec {
    neg: bool,
    mag: Nat,
    exp: i32,
}

impl Dec {
    pub fn zero() -> Dec {
        Dec {
            neg: false,
            mag: Nat::new(),
            exp: 0,
        }
    }

    pub fn one() -> Dec {
        Dec {
            neg: false,
            mag: alloc::vec![1],
            exp: 0,
        }
    }

    pub fn is_zero(&self) -> bool {
        self.mag.is_empty()
    }

    pub fn is_negative(&self) -> bool {
        self.neg
    }

    fn norm(mut self) -> Dec {
        nat::trim(&mut self.mag);
        if self.mag.is_empty() {
            return Dec::zero();
        }
        let z = self.mag.iter().take_while(|d| **d == 0).count();
        self.mag.drain(..z);
        self.exp += z as i32;
        self
    }

    /// The exponent of the leading digit. Not for zero.
    fn adjusted(&self) -> i32 {
        self.exp + self.mag.len() as i32 - 1
    }

    fn round(&mut self, digits: usize) {
        let n = self.mag.len();
        if n <= digits {
            return;
        }
        let drop = n - digits;
        let up = self.mag[drop - 1] >= 5;
        self.mag.drain(..drop);
        self.exp += drop as i32;
        if up {
            self.mag = nat::add(&self.mag, &[1]);
        }
    }

    /// Round to `WORK` digits and check the range.
    fn settle(self) -> Result<Dec, Error> {
        self.settle_in(MAX_EXP)
    }

    /// Round to `WORK` digits; above `10^max` is `Overflow`, below `10^-max`
    /// is zero.
    fn settle_in(mut self, max: i32) -> Result<Dec, Error> {
        self.round(WORK);
        let d = self.norm();
        if d.is_zero() {
            return Ok(d);
        }
        match d.adjusted() {
            a if a > max => Err(Error::Overflow),
            a if a < -max => Ok(Dec::zero()),
            _ => Ok(d),
        }
    }

    /// Digits (most significant first) times `10^exp`.
    pub(crate) fn from_be(digits: &[u8], exp: i64) -> Result<Dec, Error> {
        let lead = digits.iter().take_while(|d| **d == 0).count();
        let digits = &digits[lead..];
        if digits.is_empty() {
            return Ok(Dec::zero());
        }
        // The reader clamps `exp`, so it fits; the range is checked after
        // rounding, which can carry into a new digit.
        let mag: Nat = digits.iter().rev().copied().collect();
        Dec {
            neg: false,
            mag,
            exp: exp as i32,
        }
        .norm()
        .settle()
    }

    pub fn negate(&self) -> Dec {
        let mut d = self.clone();
        d.neg = !d.neg && !d.mag.is_empty();
        d
    }

    /// Times `10^k`, exactly.
    pub(crate) fn scale10(&self, k: i32) -> Result<Dec, Error> {
        if self.is_zero() {
            return Ok(Dec::zero());
        }
        Dec {
            neg: self.neg,
            mag: self.mag.clone(),
            exp: self.exp + k,
        }
        .settle()
    }

    pub(crate) fn add(&self, o: &Dec, ctx: &mut Ctx) -> Result<Dec, Error> {
        if self.is_zero() {
            return Ok(o.clone());
        }
        if o.is_zero() {
            return Ok(self.clone());
        }
        let (hi, lo) = if self.adjusted() >= o.adjusted() {
            (self, o)
        } else {
            (o, self)
        };
        // The smaller is too far below to show in the larger's digits.
        if hi.adjusted() - lo.adjusted() > WORK as i32 + 2 {
            return Ok(hi.clone());
        }
        let e = self.exp.min(o.exp);
        let a = nat::shl(&self.mag, (self.exp - e) as usize);
        let b = nat::shl(&o.mag, (o.exp - e) as usize);
        ctx.spend(a.len() + b.len())?;
        let (neg, mag) = if self.neg == o.neg {
            (self.neg, nat::add(&a, &b))
        } else {
            match nat::cmp(&a, &b) {
                Ordering::Equal => return Ok(Dec::zero()),
                Ordering::Greater => (self.neg, nat::sub(&a, &b)),
                Ordering::Less => (o.neg, nat::sub(&b, &a)),
            }
        };
        Dec { neg, mag, exp: e }.settle()
    }

    pub(crate) fn sub(&self, o: &Dec, ctx: &mut Ctx) -> Result<Dec, Error> {
        self.add(&o.negate(), ctx)
    }

    pub(crate) fn mul(&self, o: &Dec, ctx: &mut Ctx) -> Result<Dec, Error> {
        self.mul_in(o, ctx, MAX_EXP)
    }

    fn mul_in(&self, o: &Dec, ctx: &mut Ctx, max: i32) -> Result<Dec, Error> {
        if self.is_zero() || o.is_zero() {
            return Ok(Dec::zero());
        }
        ctx.spend(self.mag.len() * o.mag.len())?;
        let mag = nat::mul(&self.mag, &o.mag);
        Dec {
            neg: self.neg != o.neg,
            mag,
            exp: self.exp + o.exp,
        }
        .settle_in(max)
    }

    pub(crate) fn div(&self, o: &Dec, ctx: &mut Ctx) -> Result<Dec, Error> {
        self.div_in(o, ctx, MAX_EXP)
    }

    fn div_in(&self, o: &Dec, ctx: &mut Ctx, max: i32) -> Result<Dec, Error> {
        if o.is_zero() {
            return Err(Error::DivideByZero);
        }
        if self.is_zero() {
            return Ok(Dec::zero());
        }
        // Enough digits in the quotient to round to `WORK`.
        let shift = (WORK + 2 + o.mag.len()).saturating_sub(self.mag.len());
        let top = nat::shl(&self.mag, shift);
        // Per digit of the dividend: a shift of the remainder and, for the
        // digit it yields, about 4.5 compare-and-subtract passes.
        ctx.spend(top.len() * (6 * o.mag.len() + 6))?;
        let mag = nat::div(&top, &o.mag);
        let exp = self.exp - shift as i32 - o.exp;
        Dec {
            neg: self.neg != o.neg,
            mag,
            exp,
        }
        .settle_in(max)
    }

    pub(crate) fn sqrt(&self, ctx: &mut Ctx) -> Result<Dec, Error> {
        if self.neg {
            return Err(Error::Domain("the square root of a negative number"));
        }
        if self.is_zero() {
            return Ok(Dec::zero());
        }
        let (mut mag, mut exp) = (self.mag.clone(), self.exp);
        if exp % 2 != 0 {
            mag = nat::shl(&mag, 1);
            exp -= 1;
        }
        // Enough digits in the root to round to `WORK`.
        let pairs = (2 * (WORK + 2)).saturating_sub(mag.len()).div_ceil(2);
        mag = nat::shl(&mag, 2 * pairs);
        exp -= 2 * pairs as i32;
        ctx.spend(mag.len() * (WORK + 4) * 10)?;
        Dec {
            neg: false,
            mag: nat::isqrt(&mag),
            exp: exp / 2,
        }
        .settle()
    }

    /// The value as a whole number, when it is one and not too large to be
    /// an exponent.
    pub(crate) fn whole(&self) -> Result<i64, Error> {
        if self.is_zero() {
            return Ok(0);
        }
        if self.exp < 0 {
            return Err(Error::NotWhole);
        }
        if self.adjusted() > 6 {
            return Err(Error::ExponentTooBig);
        }
        let mut n: i64 = 0;
        for d in self.mag.iter().rev() {
            n = n * 10 + *d as i64;
        }
        n *= 10i64.pow(self.exp as u32);
        Ok(if self.neg { -n } else { n })
    }

    /// `self^n`, by squaring, rounding as it goes. The range is checked once,
    /// on the answer: `0.5^-33220` is `2^33220`, though `0.5^33220` alone is
    /// below the range.
    pub(crate) fn pow(&self, n: i64, ctx: &mut Ctx) -> Result<Dec, Error> {
        let mut k = n.unsigned_abs();
        if k > MAX_POW {
            return Err(Error::ExponentTooBig);
        }
        if k == 0 {
            if self.is_zero() {
                return Err(Error::Domain("zero to the power zero"));
            }
            return Ok(Dec::one());
        }
        let mut base = self.clone();
        let mut acc: Option<Dec> = None;
        while k > 0 {
            if k & 1 == 1 {
                acc = Some(match acc {
                    None => base.clone(),
                    Some(a) => a.mul_in(&base, ctx, WIDE_EXP)?,
                });
            }
            k >>= 1;
            if k > 0 {
                base = base.mul_in(&base, ctx, WIDE_EXP)?;
            }
        }
        let r = acc.unwrap_or_else(Dec::one);
        if n < 0 {
            Dec::one().div_in(&r, ctx, MAX_EXP)
        } else {
            r.settle()
        }
    }

    /// The value in at most `digits` significant digits (1 to `MAX_PRECISION`): plain
    /// when its leading digit is within `10^-6` and `10^digits`, else
    /// `d.ddde+N`. No trailing zeros.
    pub fn format(&self, digits: usize) -> String {
        let digits = digits.clamp(1, MAX_PRECISION);
        let mut d = self.clone();
        d.round(digits);
        let d = d.norm();
        if d.is_zero() {
            return String::from("0");
        }
        let mut out = String::new();
        if d.neg {
            out.push('-');
        }
        let n = d.mag.len() as i32;
        let adj = d.adjusted();
        let be: Vec<char> = d.mag.iter().rev().map(|x| (b'0' + x) as char).collect();
        if (-6..digits as i32).contains(&adj) {
            if d.exp >= 0 {
                out.extend(be.iter());
                out.extend(core::iter::repeat_n('0', d.exp as usize));
            } else if n + d.exp > 0 {
                let point = (n + d.exp) as usize;
                out.extend(be[..point].iter());
                out.push('.');
                out.extend(be[point..].iter());
            } else {
                out.push_str("0.");
                out.extend(core::iter::repeat_n('0', (-(n + d.exp)) as usize));
                out.extend(be.iter());
            }
        } else {
            out.push(be[0]);
            if be.len() > 1 {
                out.push('.');
                out.extend(be[1..].iter());
            }
            out.push('e');
            out.push(if adj < 0 { '-' } else { '+' });
            out.push_str(&alloc::format!("{}", adj.unsigned_abs()));
        }
        out
    }
}

/// Shown in 32 digits.
impl fmt::Display for Dec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.format(32))
    }
}
