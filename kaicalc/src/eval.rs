//! The expression reader. Recursive descent that evaluates as it reads, so
//! a `%` can see what is to its left. Recursion is only at a parenthesis, a
//! square root, a sign and an exponent, each counted against `max_depth`.

use crate::dec::{Ctx, Dec};
use crate::{Error, Limits};

/// The deepest nesting whatever `Limits` says.
const MAX_DEPTH: usize = 256;
/// The most digits in one literal.
const MAX_LITERAL: usize = 1000;

type R<T = Dec> = Result<T, Error>;

/// A value, and whether it was a lone `x%` (then `a + x%` is relative).
struct Val {
    v: Dec,
    pct: bool,
}

struct Eval<'a> {
    src: &'a str,
    pos: usize,
    depth: usize,
    max_depth: usize,
    ctx: Ctx,
    answer: &'a Dec,
    memory: &'a Dec,
}

/// The value, and the work spent either way.
pub(crate) fn run(input: &str, limits: &Limits, answer: &Dec, memory: &Dec) -> (R, u64) {
    let mut e = Eval {
        src: input,
        pos: 0,
        depth: 0,
        max_depth: limits.max_depth.min(MAX_DEPTH),
        ctx: Ctx {
            work: 0,
            limit: limits.max_work,
        },
        answer,
        memory,
    };
    let result = if input.len() > limits.max_input {
        Err(Error::TooLong)
    } else {
        e.whole()
    };
    (result, e.ctx.work)
}

impl Eval<'_> {
    fn whole(&mut self) -> R {
        self.skip();
        if self.peek().is_none() {
            return Err(Error::Empty);
        }
        let v = self.expr()?;
        self.skip();
        match self.peek() {
            None => Ok(v),
            Some(_) => Err(Error::Syntax(self.pos)),
        }
    }

    fn peek(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn skip(&mut self) {
        while let Some(c) = self.peek().filter(|c| c.is_whitespace()) {
            self.pos += c.len_utf8();
        }
    }

    /// Take the next character if it is one of `set`.
    fn op(&mut self, set: &[char]) -> Option<char> {
        self.skip();
        let c = self.peek().filter(|c| set.contains(c))?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn nest<T>(&mut self, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        if self.depth >= self.max_depth {
            return Err(Error::TooDeep);
        }
        self.depth += 1;
        let out = f(self);
        self.depth -= 1;
        out
    }

    fn expr(&mut self) -> R {
        let mut left = self.term()?.v;
        while let Some(op) = self.op(&['+', '-', '−']) {
            let right = self.term()?;
            // `a + x%` is `x%` of `a`.
            let right = if right.pct {
                left.mul(&right.v, &mut self.ctx)?
            } else {
                right.v
            };
            left = if op == '+' {
                left.add(&right, &mut self.ctx)?
            } else {
                left.sub(&right, &mut self.ctx)?
            };
        }
        Ok(left)
    }

    fn term(&mut self) -> R<Val> {
        let mut left = self.unary()?;
        while let Some(op) = self.op(&['*', '/', '×', '÷']) {
            let right = self.unary()?.v;
            left.v = if matches!(op, '*' | '×') {
                left.v.mul(&right, &mut self.ctx)?
            } else {
                left.v.div(&right, &mut self.ctx)?
            };
            left.pct = false;
        }
        Ok(left)
    }

    fn unary(&mut self) -> R<Val> {
        match self.op(&['-', '−', '+']) {
            Some('+') => self.nest(Self::unary),
            Some(_) => {
                let v = self.nest(Self::unary)?;
                Ok(Val {
                    v: v.v.negate(),
                    pct: v.pct,
                })
            }
            None => self.power(),
        }
    }

    fn power(&mut self) -> R<Val> {
        let base = self.postfix()?;
        if self.op(&['^']).is_none() {
            return Ok(base);
        }
        // Right to left: the exponent is itself a unary.
        let n = self.nest(Self::unary)?.v.whole()?;
        let v = base.v.pow(n, &mut self.ctx)?;
        Ok(Val { v, pct: false })
    }

    fn postfix(&mut self) -> R<Val> {
        let mut v = self.primary()?;
        let mut pct = false;
        while self.op(&['%']).is_some() {
            v = v.scale10(-2)?;
            pct = true;
        }
        Ok(Val { v, pct })
    }

    fn primary(&mut self) -> R {
        self.skip();
        match self.peek() {
            None => Err(Error::UnexpectedEnd),
            Some('(') => {
                self.pos += 1;
                let v = self.nest(Self::expr)?;
                if self.op(&[')']).is_some() {
                    Ok(v)
                } else if self.peek().is_none() {
                    Err(Error::UnexpectedEnd)
                } else {
                    Err(Error::Syntax(self.pos))
                }
            }
            Some('√') => {
                self.pos += '√'.len_utf8();
                let v = self.nest(Self::primary)?;
                v.sqrt(&mut self.ctx)
            }
            Some(c) if c.is_ascii_digit() || c == '.' => self.number(),
            Some(c) if c.is_ascii_alphabetic() => self.name(),
            Some(_) => Err(Error::Syntax(self.pos)),
        }
    }

    fn name(&mut self) -> R {
        let start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
            self.pos += 1;
        }
        let word = &self.src[start..self.pos];
        if word.eq_ignore_ascii_case("ans") {
            Ok(self.answer.clone())
        } else if word.eq_ignore_ascii_case("mr") {
            Ok(self.memory.clone())
        } else if word.eq_ignore_ascii_case("sqrt") {
            self.skip();
            if self.peek() != Some('(') {
                return Err(if self.peek().is_none() {
                    Error::UnexpectedEnd
                } else {
                    Error::Syntax(self.pos)
                });
            }
            let v = self.nest(Self::primary)?;
            v.sqrt(&mut self.ctx)
        } else {
            Err(Error::UnknownName)
        }
    }

    /// `12`, `1.5`, `.5`, `5.`, and an exponent: `1.5e3`, `2E-4`.
    fn number(&mut self) -> R {
        let bytes = self.src.as_bytes();
        let start = self.pos;
        let mut digits: alloc::vec::Vec<u8> = alloc::vec::Vec::new();
        let mut frac = 0usize;
        let mut seen_point = false;
        let mut any = false;
        while let Some(&b) = bytes.get(self.pos) {
            match b {
                b'0'..=b'9' => {
                    any = true;
                    if digits.len() >= MAX_LITERAL {
                        return Err(Error::TooManyDigits);
                    }
                    digits.push(b - b'0');
                    frac += usize::from(seen_point);
                }
                b'.' if !seen_point => seen_point = true,
                _ => break,
            }
            self.pos += 1;
        }
        if !any {
            return Err(Error::Syntax(start));
        }
        let mut exp: i64 = 0;
        if matches!(bytes.get(self.pos), Some(b'e' | b'E')) {
            let mut at = self.pos + 1;
            let neg = matches!(bytes.get(at), Some(b'-'));
            if matches!(bytes.get(at), Some(b'-' | b'+')) {
                at += 1;
            }
            if bytes.get(at).is_some_and(u8::is_ascii_digit) {
                while let Some(&b) = bytes.get(at).filter(|b| b.is_ascii_digit()) {
                    exp = (exp * 10 + (b - b'0') as i64).min(1_000_000_000);
                    at += 1;
                }
                self.pos = at;
                if neg {
                    exp = -exp;
                }
            }
        }
        Dec::from_be(&digits, exp - frac as i64)
    }
}
