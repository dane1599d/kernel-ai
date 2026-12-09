//! kaicalc, the Calculator's engine.
//!
//! Expressions in exact decimal: `0.1 + 0.2` is `0.3`. Add, subtract and
//! multiply are exact; a result past 128 significant digits, and every divide
//! and square root, is rounded to 128, half away from zero. Results are shown
//! in the precision asked for (32 by default, at most 100), so `1/3*3` shows
//! as `1`: the 28 digits past the most shown are guard digits. A power is
//! rounded at each of up to about 32 multiplies, so it can differ from the
//! correctly rounded value in its last digits; shown in 100, only for a
//! value within 10^-26 of a rounding tie.
//!
//! Grammar, tightest first:
//! - a number (`12`, `.5`, `1.5e3`), `(expr)`, `sqrt(expr)`, `√x`, `ans`
//!   (the last answer), `mr` (memory);
//! - postfix `%`;
//! - `^` with a whole exponent, right to left; the exponent may be signed or
//!   an expression (`2^-2`, `2^(1+2)`); `2^3%` is an exponent of 0.03;
//! - unary `-`, `+`: `-2^2` is `-4`;
//! - `*` `/` `×` `÷`;
//! - `+` `-` `−`.
//!
//! `%` is as Windows 11's Calculator does it: alone or under `*` and `/` it
//! is a hundredth (`200*10%` is 20, `200/10%` is 2000); as the whole right
//! side of `+` or `-` it is that part of the left side (`50+10%` is 55,
//! `100+10+10%` is 121).
//!
//! Ceilings (`Limits`): input bytes, nesting (at most 256
//! whatever is asked: a level is a few stack frames), work. Fixed: 1000 digits in a
//! literal, decimal exponents within ±10000 (above is `Overflow`, below is
//! zero), a whole exponent up to 99999 (a power is checked
//! against the range once, on its answer). Work is metered in digit steps and
//! spent before each operation, so no input costs more than `max_work`.
//! Errors are values; nothing panics.
//!
//! [`radix`] is programmer mode, beside the decimal engine: hex, decimal,
//! octal and binary whole numbers of 8 to 64 bits, signed or not.
//!
//! no_std with alloc; no dependencies.

#![no_std]

extern crate alloc;

mod dec;
mod eval;
mod nat;
pub mod radix;

pub use dec::{Dec, MAX_EXP, MAX_POW, MAX_PRECISION, WORK};

use core::fmt;

/// Ceilings on one evaluation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Bytes of input.
    pub max_input: usize,
    /// Nested parentheses, square roots, signs and exponents.
    pub max_depth: usize,
    /// Digit steps of arithmetic.
    pub max_work: u64,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_input: 4096,
            max_depth: 64,
            max_work: 20_000_000,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Nothing to evaluate.
    Empty,
    /// Input past `max_input`.
    TooLong,
    /// Something that is not part of an expression, at this byte.
    Syntax(usize),
    /// The expression stops where more is needed.
    UnexpectedEnd,
    /// Nesting past `max_depth`.
    TooDeep,
    /// A literal with more than 1000 digits.
    TooManyDigits,
    /// A result with a decimal exponent past 10000.
    Overflow,
    DivideByZero,
    /// Square root of a negative, or zero to the power zero.
    Domain(&'static str),
    /// An exponent that is not a whole number.
    NotWhole,
    /// An exponent past 99999.
    ExponentTooBig,
    /// A name that is not `ans`, `mr` or `sqrt`.
    UnknownName,
    /// Arithmetic past `max_work`.
    TooMuchWork,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Empty => f.write_str("nothing to calculate"),
            Error::TooLong => f.write_str("the expression is too long"),
            Error::Syntax(at) => write!(f, "not understood at byte {at}"),
            Error::UnexpectedEnd => f.write_str("the expression ends too soon"),
            Error::TooDeep => f.write_str("nested too deeply"),
            Error::TooManyDigits => f.write_str("a number has too many digits"),
            Error::Overflow => f.write_str("the result is too large"),
            Error::DivideByZero => f.write_str("cannot divide by zero"),
            Error::Domain(what) => write!(f, "undefined: {what}"),
            Error::NotWhole => f.write_str("the exponent must be a whole number"),
            Error::ExponentTooBig => f.write_str("the exponent is too large"),
            Error::UnknownName => f.write_str("unknown name"),
            Error::TooMuchWork => f.write_str("the calculation is too much work"),
        }
    }
}

/// A calculator: the last answer, the memory, the ceilings and the precision.
#[derive(Clone, Debug)]
pub struct Calc {
    limits: Limits,
    precision: usize,
    answer: Dec,
    memory: Dec,
    work: u64,
}

impl Default for Calc {
    fn default() -> Calc {
        Calc::new()
    }
}

impl Calc {
    pub fn new() -> Calc {
        Calc::with_limits(Limits::default())
    }

    pub fn with_limits(limits: Limits) -> Calc {
        Calc {
            limits,
            precision: 32,
            answer: Dec::zero(),
            memory: Dec::zero(),
            work: 0,
        }
    }

    /// Digits results are shown in: 1 to 100, clamped.
    pub fn set_precision(&mut self, digits: usize) {
        self.precision = digits.clamp(1, MAX_PRECISION);
    }

    pub fn precision(&self) -> usize {
        self.precision
    }

    pub fn answer(&self) -> &Dec {
        &self.answer
    }

    pub fn memory(&self) -> &Dec {
        &self.memory
    }

    /// Digit steps the last evaluation spent, failed or not.
    pub fn last_work(&self) -> u64 {
        self.work
    }

    /// A value as text in this calculator's precision.
    pub fn show(&self, value: &Dec) -> alloc::string::String {
        value.format(self.precision)
    }

    /// Evaluate an expression. A success becomes the last answer; a failure
    /// changes nothing.
    pub fn eval(&mut self, input: &str) -> Result<Dec, Error> {
        let (result, work) = eval::run(input, &self.limits, &self.answer, &self.memory);
        self.work = work;
        let value = result?;
        self.answer = value.clone();
        Ok(value)
    }

    /// One line as typed: `M+` and `M-` add or subtract the last answer from
    /// memory, `MC` clears it (each returns the memory); anything else is an
    /// expression.
    pub fn run(&mut self, line: &str) -> Result<Dec, Error> {
        if line.len() > self.limits.max_input {
            return Err(Error::TooLong);
        }
        match line.trim().to_ascii_lowercase().as_str() {
            "m+" => self.memory_add(),
            "m-" => self.memory_sub(),
            "mc" => Ok(self.memory_clear()),
            _ => self.eval(line),
        }
    }

    pub fn memory_add(&mut self) -> Result<Dec, Error> {
        let mut ctx = dec::Ctx {
            work: 0,
            limit: self.limits.max_work,
        };
        self.memory = self.memory.add(&self.answer, &mut ctx)?;
        Ok(self.memory.clone())
    }

    pub fn memory_sub(&mut self) -> Result<Dec, Error> {
        let mut ctx = dec::Ctx {
            work: 0,
            limit: self.limits.max_work,
        };
        self.memory = self.memory.sub(&self.answer, &mut ctx)?;
        Ok(self.memory.clone())
    }

    pub fn memory_clear(&mut self) -> Dec {
        self.memory = Dec::zero();
        self.memory.clone()
    }
}
