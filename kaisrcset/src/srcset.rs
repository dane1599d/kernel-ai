//! The srcset parser and the candidate choice.

use crate::{Error, MAX_CANDIDATES, MAX_SRCSET};
use alloc::vec::Vec;

/// One image of a srcset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Candidate<'a> {
    /// As written, not resolved.
    pub url: &'a str,
    /// A `w` descriptor: the image's width in px.
    pub width: Option<u32>,
    /// An `x` descriptor: the pixel density it is for.
    pub density: Option<f64>,
}

/// The candidate chosen, and the density it is for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Selected<'a> {
    pub url: &'a str,
    /// Image pixels per CSS px: its `x`, or its `w` over the slot width, or 1.
    pub density: f64,
}

fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0C | b'\r')
}

/// A valid non-negative integer: ASCII digits only, and within u32.
fn parse_uint(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// A valid floating-point number (an optional `-`, digits with an optional
/// fraction, or a fraction alone, and an optional exponent), finite.
pub(crate) fn parse_float(s: &str) -> Option<f64> {
    let b = s.as_bytes();
    let mut i = usize::from(b.first() == Some(&b'-'));
    let digits = |i: &mut usize| {
        let at = *i;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i - at
    };
    let whole = digits(&mut i);
    let mut frac = 0;
    if i < b.len() && b[i] == b'.' {
        i += 1;
        frac = digits(&mut i);
        if frac == 0 {
            return None;
        }
    }
    if whole + frac == 0 {
        return None;
    }
    if i < b.len() && matches!(b[i], b'e' | b'E') {
        i += 1;
        if i < b.len() && matches!(b[i], b'+' | b'-') {
            i += 1;
        }
        if digits(&mut i) == 0 {
            return None;
        }
    }
    if i != b.len() {
        return None;
    }
    s.parse::<f64>().ok().filter(|v| v.is_finite())
}

#[derive(Default)]
struct Parsed {
    width: Option<u32>,
    density: Option<f64>,
    h: Option<u32>,
    error: bool,
}

impl Parsed {
    /// One descriptor, with the standard's rules for what may go with what.
    fn apply(&mut self, d: &str) {
        // The last character, ASCII or the descriptor is bad (and then the cut
        // below, at a character boundary, is never made).
        let Some(last) = d.chars().next_back().filter(char::is_ascii) else {
            self.error = true;
            return;
        };
        let body = &d[..d.len() - 1];
        match last {
            'w' => {
                if self.width.is_some() || self.density.is_some() {
                    self.error = true;
                }
                match parse_uint(body) {
                    Some(v) if v > 0 => self.width = Some(v),
                    _ => self.error = true,
                }
            }
            'x' => {
                if self.width.is_some() || self.density.is_some() || self.h.is_some() {
                    self.error = true;
                }
                match parse_float(body) {
                    Some(v) if v >= 0.0 => self.density = Some(v),
                    _ => self.error = true,
                }
            }
            'h' => {
                if self.h.is_some() || self.density.is_some() {
                    self.error = true;
                }
                match parse_uint(body) {
                    Some(v) if v > 0 => self.h = Some(v),
                    _ => self.error = true,
                }
            }
            _ => self.error = true,
        }
    }
}

/// Parses a srcset attribute into its candidates, in order: the standard's
/// "parse a srcset attribute". A candidate with a bad descriptor is dropped and
/// the rest go on. URLs may hold commas (the comma ends a URL only when it is
/// the last character); descriptors end at a comma outside parentheses.
pub fn parse_srcset(input: &str) -> Result<Vec<Candidate<'_>>, Error> {
    if input.len() > MAX_SRCSET {
        return Err(Error::TooLong);
    }
    let b = input.as_bytes();
    let n = b.len();
    let mut i = 0;
    let mut out = Vec::new();
    loop {
        while i < n && (is_ws(b[i]) || b[i] == b',') {
            i += 1;
        }
        if i >= n {
            return Ok(out);
        }
        let start = i;
        while i < n && !is_ws(b[i]) {
            i += 1;
        }
        let mut url = &input[start..i];
        let mut p = Parsed::default();
        if url.ends_with(',') {
            // A URL that ends with commas has no descriptors.
            url = url.trim_end_matches(',');
        } else {
            // The descriptor tokenizer: to a comma outside parentheses.
            let mut cur: Option<usize> = None;
            let mut paren = false;
            loop {
                if i >= n {
                    if let Some(s) = cur {
                        p.apply(&input[s..i]);
                    }
                    break;
                }
                let c = b[i];
                if paren {
                    paren = c != b')';
                    i += 1;
                } else if is_ws(c) {
                    if let Some(s) = cur.take() {
                        p.apply(&input[s..i]);
                    }
                    i += 1;
                } else if c == b',' {
                    if let Some(s) = cur.take() {
                        p.apply(&input[s..i]);
                    }
                    i += 1;
                    break;
                } else {
                    cur.get_or_insert(i);
                    paren = c == b'(';
                    i += 1;
                }
            }
            if p.h.is_some() && p.width.is_none() {
                p.error = true;
            }
        }
        if !p.error {
            if out.len() >= MAX_CANDIDATES {
                return Err(Error::TooMany);
            }
            out.push(Candidate {
                url,
                width: p.width,
                density: p.density,
            });
        }
    }
}

/// Chooses an image: the one whose density is the least that is at least `dpr`,
/// or the greatest there is when none reaches it; equal densities keep the
/// first written (the later are dropped).
///
/// `slot_px` is the width the image will be drawn at ([`crate::Sizes::slot_width`]),
/// for the `w` descriptors: a `w` candidate's density is its width over the
/// slot. With any `w` candidate, those with `x` or no descriptor are left out;
/// otherwise a candidate with no descriptor is 1x. `dpr` that is not above zero
/// (or not a number) is taken as 1, and so is a `slot_px` that is not.
pub fn select<'a>(c: &[Candidate<'a>], slot_px: f64, dpr: f64) -> Option<Selected<'a>> {
    let dpr = if dpr > 0.0 && dpr.is_finite() {
        dpr
    } else {
        1.0
    };
    let slot = if slot_px > 0.0 && slot_px.is_finite() {
        slot_px
    } else {
        1.0
    };
    let wide = c.iter().any(|k| k.width.is_some());
    let density = |k: &Candidate<'a>| -> Option<f64> {
        match (k.width, k.density) {
            (Some(w), _) => Some(f64::from(w) / slot),
            (None, _) if wide => None,
            (None, Some(x)) => Some(x),
            (None, None) => Some(1.0),
        }
    };
    // The least density reaching `dpr`, else the greatest; first among equals.
    let mut up: Option<(f64, &Candidate<'a>)> = None;
    let mut top: Option<(f64, &Candidate<'a>)> = None;
    for k in c {
        let Some(d) = density(k) else { continue };
        if d >= dpr && up.is_none_or(|(u, _)| d < u) {
            up = Some((d, k));
        }
        if top.is_none_or(|(t, _)| d > t) {
            top = Some((d, k));
        }
    }
    let (density, k) = up.or(top)?;
    Some(Selected {
        url: k.url,
        density,
    })
}
