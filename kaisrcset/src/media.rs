//! The sizes attribute: a list of `[media condition] length`, the first whose
//! condition holds giving the slot width.

use crate::{Error, MAX_DEPTH, MAX_ENTRIES, MAX_SIZES};
use alloc::boxed::Box;
use alloc::vec::Vec;

/// The numbers a condition and a length are worked out against.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Env {
    /// The viewport's width in CSS px: what `vw` is a hundredth of, and what a
    /// width condition compares.
    pub viewport_w: f64,
    /// The font size in px that `em` is.
    pub em: f64,
}

/// A length this crate knows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Len {
    Px(f64),
    Em(f64),
    Vw(f64),
}

impl Len {
    pub fn px(self, env: &Env) -> f64 {
        match self {
            Len::Px(v) => v,
            Len::Em(v) => v * env.em,
            Len::Vw(v) => v * env.viewport_w / 100.0,
        }
    }
}

/// How a width is compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Ge,
    Le,
    Gt,
    Lt,
    Eq,
}

/// A media condition, as far as sizes needs: width against a length, with
/// `and`, `or` and `not`. Anything else is `Unknown`, which is never true.
#[derive(Clone, Debug, PartialEq)]
pub enum Cond {
    Width(Len, Cmp),
    And(Vec<Cond>),
    Or(Vec<Cond>),
    Not(Box<Cond>),
    Unknown,
}

/// The viewport's width compared with a length: `(min-width: L)` is `Ge`,
/// `(max-width: L)` is `Le`, `(width: L)` and `(width = L)` are `Eq`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cmp(Op);

/// The size of an entry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Size {
    Length(Len),
    /// `calc()` and its kin, or a unit this crate does not work out.
    Unsupported,
}

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    cond: Option<Cond>,
    size: Size,
}

/// A parsed sizes attribute.
#[derive(Clone, Debug, PartialEq)]
pub struct Sizes {
    entries: Vec<Entry>,
}

fn is_ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0C' | '\r')
}

/// `number` then a unit (nothing for zero): a length, or `Unsupported` for a
/// unit or function not worked out here, or `None` for what is not a size at all.
fn size_value(v: &str) -> Option<Size> {
    let lower =
        |p: &str| v.len() >= p.len() && v.as_bytes()[..p.len()].eq_ignore_ascii_case(p.as_bytes());
    if ["calc(", "min(", "max(", "clamp(", "env(", "var("]
        .iter()
        .any(|p| lower(p))
    {
        return v.ends_with(')').then_some(Size::Unsupported);
    }
    let b = v.as_bytes();
    let mut i = usize::from(matches!(b.first(), Some(b'+')));
    let start = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let whole = i - start;
    let mut frac = 0;
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let f = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        frac = i - f;
        if frac == 0 {
            return None;
        }
    }
    if whole + frac == 0 {
        return None;
    }
    let n: f64 = v[start..i].parse().ok().filter(|n: &f64| n.is_finite())?;
    let unit = &v[i..];
    let ok_unit = unit.bytes().all(|c| c.is_ascii_alphabetic()) || unit == "%";
    if !ok_unit {
        return None;
    }
    Some(match () {
        _ if unit.is_empty() => {
            if n != 0.0 {
                return None;
            }
            Size::Length(Len::Px(0.0))
        }
        _ if unit.eq_ignore_ascii_case("px") => Size::Length(Len::Px(n)),
        _ if unit.eq_ignore_ascii_case("em") => Size::Length(Len::Em(n)),
        _ if unit.eq_ignore_ascii_case("vw") => Size::Length(Len::Vw(n)),
        _ => Size::Unsupported,
    })
}

fn length(v: &str) -> Option<Len> {
    match size_value(v.trim_matches(is_ws))? {
        Size::Length(l) => Some(l),
        Size::Unsupported => None,
    }
}

/// `(feature)` content: `min-width: L`, `max-width: L`, `width: L` or a range.
fn feature(inner: &str) -> Cond {
    let inner = inner.trim_matches(is_ws);
    if let Some((name, value)) = inner.split_once(':') {
        let op = match name.trim_matches(is_ws).to_ascii_lowercase().as_str() {
            "min-width" => Op::Ge,
            "max-width" => Op::Le,
            "width" => Op::Eq,
            _ => return Cond::Unknown,
        };
        return length(value).map_or(Cond::Unknown, |l| Cond::Width(l, Cmp(op)));
    }
    for (sym, op, flip) in [
        (">=", Op::Ge, Op::Le),
        ("<=", Op::Le, Op::Ge),
        (">", Op::Gt, Op::Lt),
        ("<", Op::Lt, Op::Gt),
        ("=", Op::Eq, Op::Eq),
    ] {
        if let Some((l, r)) = inner.split_once(sym) {
            let (l, r) = (l.trim_matches(is_ws), r.trim_matches(is_ws));
            if l.eq_ignore_ascii_case("width") {
                return length(r).map_or(Cond::Unknown, |v| Cond::Width(v, Cmp(op)));
            }
            if r.eq_ignore_ascii_case("width") {
                return length(l).map_or(Cond::Unknown, |v| Cond::Width(v, Cmp(flip)));
            }
            break;
        }
    }
    Cond::Unknown
}

/// The text inside the parenthesis at the start of `s`, and what follows it;
/// `None` if `s` does not start with a balanced one.
fn group(s: &str) -> Option<(&str, &str)> {
    if !s.starts_with('(') {
        return None;
    }
    let mut depth = 0usize;
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((&s[1..i], &s[i + 1..]));
                }
            }
            _ => {}
        }
    }
    None
}

fn keyword<'a>(s: &'a str, word: &str) -> Option<&'a str> {
    let s = s.trim_start_matches(is_ws);
    let n = word.len();
    let head = s.get(..n)?;
    let rest = &s[n..];
    (head.eq_ignore_ascii_case(word) && rest.starts_with(|c: char| is_ws(c) || c == '('))
        .then_some(rest)
}

/// A term in parentheses: a nested condition or a feature.
fn term(s: &str, depth: usize) -> Option<(Cond, &str)> {
    let (inner, rest) = group(s.trim_start_matches(is_ws))?;
    let t = inner.trim_matches(is_ws);
    let nested = t.starts_with('(') || keyword(t, "not").is_some();
    let c = if nested {
        cond(t, depth + 1)
    } else {
        feature(t)
    };
    Some((c, rest))
}

/// `not (..)`, or `(..)` joined by `and` or by `or` (not mixed).
fn cond(s: &str, depth: usize) -> Cond {
    if depth > MAX_DEPTH {
        return Cond::Unknown;
    }
    let s = s.trim_matches(is_ws);
    if let Some(rest) = keyword(s, "not") {
        return match term(rest, depth) {
            Some((c, tail)) if tail.trim_matches(is_ws).is_empty() => Cond::Not(Box::new(c)),
            _ => Cond::Unknown,
        };
    }
    let Some((first, mut rest)) = term(s, depth) else {
        return Cond::Unknown;
    };
    let mut terms = alloc::vec![first];
    let mut joiner: Option<bool> = None; // true: and
    loop {
        if rest.trim_matches(is_ws).is_empty() {
            break;
        }
        let (is_and, after) = if let Some(a) = keyword(rest, "and") {
            (true, a)
        } else if let Some(a) = keyword(rest, "or") {
            (false, a)
        } else {
            return Cond::Unknown;
        };
        if joiner.is_some_and(|j| j != is_and) {
            return Cond::Unknown;
        }
        joiner = Some(is_and);
        let Some((t, tail)) = term(after, depth) else {
            return Cond::Unknown;
        };
        terms.push(t);
        rest = tail;
    }
    match joiner {
        None => terms.pop().unwrap_or(Cond::Unknown),
        Some(true) => Cond::And(terms),
        Some(false) => Cond::Or(terms),
    }
}

fn eval(c: &Cond, env: &Env) -> Option<bool> {
    match c {
        Cond::Width(l, Cmp(op)) => {
            let (w, v) = (env.viewport_w, l.px(env));
            Some(match op {
                Op::Ge => w >= v,
                Op::Le => w <= v,
                Op::Gt => w > v,
                Op::Lt => w < v,
                Op::Eq => w == v,
            })
        }
        Cond::Not(c) => eval(c, env).map(|b| !b),
        Cond::And(v) => {
            let all: Vec<Option<bool>> = v.iter().map(|c| eval(c, env)).collect();
            if all.contains(&Some(false)) {
                Some(false)
            } else if all.contains(&None) {
                None
            } else {
                Some(true)
            }
        }
        Cond::Or(v) => {
            let all: Vec<Option<bool>> = v.iter().map(|c| eval(c, env)).collect();
            if all.contains(&Some(true)) {
                Some(true)
            } else if all.contains(&None) {
                None
            } else {
                Some(false)
            }
        }
        Cond::Unknown => None,
    }
}

/// One comma-separated entry: its media condition (all but the last component)
/// and its size (the last).
fn entry(text: &str) -> Option<Entry> {
    let t = text.trim_matches(is_ws);
    if t.is_empty() {
        return None;
    }
    // The last component: after the last whitespace outside parentheses.
    let mut depth = 0usize;
    let mut last = 0;
    for (i, c) in t.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            c if is_ws(c) && depth == 0 => last = i + c.len_utf8(),
            _ => {}
        }
    }
    let size = size_value(&t[last..])?;
    let head = t[..last].trim_matches(is_ws);
    let cond = (!head.is_empty()).then(|| cond(head, 0));
    Some(Entry { cond, size })
}

impl Sizes {
    /// Parses a sizes attribute. An entry that is not a size (garbage, a
    /// negative length, unbalanced parentheses) is skipped, as the standard has
    /// it; one whose size is valid but not worked out here is kept as
    /// [`Size::Unsupported`].
    pub fn parse(input: &str) -> Result<Sizes, Error> {
        if input.len() > MAX_SIZES {
            return Err(Error::TooLong);
        }
        let mut entries = Vec::new();
        let (mut start, mut depth, mut bad, mut pieces) = (0usize, 0usize, false, 0usize);
        let mut finish = |piece: &str, bad: bool, entries: &mut Vec<Entry>| -> Result<(), Error> {
            if piece.trim_matches(is_ws).is_empty() {
                return Ok(());
            }
            pieces += 1;
            if pieces > MAX_ENTRIES {
                return Err(Error::TooMany);
            }
            if !bad {
                entries.extend(entry(piece));
            }
            Ok(())
        };
        for (i, c) in input.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    if depth == 0 {
                        bad = true;
                    } else {
                        depth -= 1;
                    }
                }
                ',' if depth == 0 => {
                    finish(&input[start..i], bad, &mut entries)?;
                    start = i + 1;
                    bad = false;
                }
                _ => {}
            }
        }
        finish(&input[start..], bad || depth > 0, &mut entries)?;
        Ok(Sizes { entries })
    }

    /// The slot width in px: the size of the first entry whose condition holds.
    /// That is `100vw` when none does, or when the one that does is
    /// unsupported or not above zero.
    pub fn slot_width(&self, env: &Env) -> f64 {
        let fallback = if env.viewport_w > 0.0 && env.viewport_w.is_finite() {
            env.viewport_w
        } else {
            1.0
        };
        for e in &self.entries {
            if e.cond.as_ref().is_none_or(|c| eval(c, env) == Some(true)) {
                return match e.size {
                    Size::Length(l) => {
                        let px = l.px(env);
                        if px > 0.0 && px.is_finite() {
                            px
                        } else {
                            fallback
                        }
                    }
                    Size::Unsupported => fallback,
                };
            }
        }
        fallback
    }

    /// The entries, for a caller that wants to see them.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}
