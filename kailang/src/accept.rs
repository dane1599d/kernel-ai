//! `Accept-Language` (RFC 9110 §12.5.4): a comma-separated list of language
//! ranges, each with an optional `;q=` weight from 0 to 1 in thousandths.

use crate::matching::{Range, lookup};
use crate::{Error, LanguageTag, MAX_HEADER_LEN, MAX_RANGES};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

/// A range and its weight in thousandths: 1000 is `q=1`, 0 is "not acceptable".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preference {
    pub range: Range,
    pub q: u16,
}

/// A parsed list, in the order it was given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcceptLanguage {
    prefs: Vec<Preference>,
}

/// RFC 9110's qvalue: `0` with up to three decimals, or `1` with up to three
/// zeros. Thousandths, or `BadQuality`.
fn qvalue(s: &str) -> Result<u16, Error> {
    let (whole, frac) = match s.split_once('.') {
        Some((w, f)) => (w, f),
        None => (s, ""),
    };
    if frac.len() > 3 || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::BadQuality);
    }
    let mut thousandths: u16 = 0;
    for (i, b) in frac.bytes().enumerate() {
        thousandths += u16::from(b - b'0') * [100, 10, 1][i];
    }
    match whole {
        "0" => Ok(thousandths),
        "1" if thousandths == 0 => Ok(1000),
        _ => Err(Error::BadQuality),
    }
}

impl AcceptLanguage {
    /// Reads a header value. Empty list elements are skipped (RFC 9110 §5.6.1);
    /// an unknown parameter, spaces inside `q=`, or a weight outside the
    /// grammar is `BadQuality`.
    pub fn parse(header: &str) -> Result<AcceptLanguage, Error> {
        if header.len() > MAX_HEADER_LEN {
            return Err(Error::HeaderTooLong);
        }
        if header.bytes().any(|b| b >= 0x80) {
            return Err(Error::NonAscii);
        }
        let mut prefs = Vec::new();
        for element in header.split(',') {
            let element = element.trim_matches([' ', '\t']);
            if element.is_empty() {
                continue;
            }
            if prefs.len() == MAX_RANGES {
                return Err(Error::TooManyRanges);
            }
            let (range, weight) = match element.split_once(';') {
                Some((r, w)) => (
                    r.trim_matches([' ', '\t']),
                    Some(w.trim_matches([' ', '\t'])),
                ),
                None => (element, None),
            };
            let q = match weight {
                None => 1000,
                Some(w) => {
                    let v = w
                        .get(..2)
                        .filter(|p| p.eq_ignore_ascii_case("q="))
                        .map(|_| &w[2..])
                        .ok_or(Error::BadQuality)?;
                    qvalue(v)?
                }
            };
            prefs.push(Preference {
                range: Range::parse(range)?,
                q,
            });
        }
        Ok(AcceptLanguage { prefs })
    }

    /// A list from preferences the caller made: at most [`MAX_RANGES`], each q
    /// at most 1000, and a header of at most [`MAX_HEADER_LEN`] bytes, so what
    /// is built is what [`AcceptLanguage::parse`] reads back.
    pub fn new(prefs: Vec<Preference>) -> Result<AcceptLanguage, Error> {
        if prefs.len() > MAX_RANGES {
            return Err(Error::TooManyRanges);
        }
        if prefs.iter().any(|p| p.q > 1000) {
            return Err(Error::BadQuality);
        }
        let list = AcceptLanguage { prefs };
        if list.to_header().len() > MAX_HEADER_LEN {
            return Err(Error::HeaderTooLong);
        }
        Ok(list)
    }

    /// The person's tags, most wanted first, as a list: `q` 1, 0.97, 0.94, ...
    /// (1000 less 30 for each place), strictly falling to 0.07 at the 32nd, so
    /// the order holds under any reader.
    pub fn from_tags(tags: &[LanguageTag]) -> Result<AcceptLanguage, Error> {
        let prefs = tags
            .iter()
            .enumerate()
            .map(|(i, t)| Preference {
                range: Range::of(t),
                q: 1000u16.saturating_sub(30 * i.min(31) as u16),
            })
            .collect();
        AcceptLanguage::new(prefs)
    }

    /// The list as it was given.
    pub fn preferences(&self) -> &[Preference] {
        &self.prefs
    }

    /// The ranges the person accepts, best first: weight above 0, highest
    /// first, equal weights in the order given.
    pub fn priority(&self) -> Vec<Range> {
        let mut ps: Vec<&Preference> = self.prefs.iter().filter(|p| p.q > 0).collect();
        ps.sort_by_key(|p| core::cmp::Reverse(p.q));
        ps.into_iter().map(|p| p.range.clone()).collect()
    }

    /// The ranges given with `q=0`: not acceptable.
    pub fn refused(&self) -> Vec<Range> {
        self.prefs
            .iter()
            .filter(|p| p.q == 0)
            .map(|p| p.range.clone())
            .collect()
    }

    /// The weight the list gives `tag`: that of the longest range that matches
    /// it (`*` the shortest), as HTTP has it, so `en, *;q=0` accepts `en` and
    /// `en-US, en;q=0` accepts `en-US`. `None` when no range matches.
    pub fn weight_of(&self, tag: &LanguageTag) -> Option<u16> {
        self.prefs
            .iter()
            .filter(|p| crate::matching::matches(&p.range, tag))
            .fold(None::<(usize, u16)>, |best, p| {
                let len = match &p.range {
                    Range::Wildcard => 0,
                    Range::Tags(t) => t.as_str().len() + 1,
                };
                match best {
                    Some((l, _)) if l >= len => best,
                    _ => Some((len, p.q)),
                }
            })
            .map(|(_, q)| q)
    }

    /// The tag of `available` for the person: RFC 4647 lookup over
    /// [`AcceptLanguage::priority`], among the tags the list does not refuse
    /// (those whose [`AcceptLanguage::weight_of`] is not 0). A tag no range
    /// matches stays, since lookup reaches it by cutting a longer range.
    pub fn best_match<'a>(&self, available: &'a [LanguageTag]) -> Option<&'a LanguageTag> {
        let allowed: Vec<LanguageTag> = available
            .iter()
            .filter(|t| self.weight_of(t) != Some(0))
            .cloned()
            .collect();
        let chosen = lookup(&self.priority(), &allowed)?;
        available.iter().find(|t| *t == chosen)
    }

    /// The header value: `en-us, de;q=0.8`. A weight of 1 is left out, and a
    /// weight is written with the fewest decimals.
    pub fn to_header(&self) -> String {
        let mut out = String::new();
        for (i, p) in self.prefs.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            out.push_str(p.range.as_str());
            match p.q {
                1000 => {}
                0 => out.push_str(";q=0"),
                q => {
                    let _ = write!(out, ";q=0.{:03}", q);
                    while out.ends_with('0') {
                        out.pop();
                    }
                }
            }
        }
        out
    }
}
