//! RFC 4647 matching: language ranges, lookup, basic filtering, and a tag's
//! fallback chain.

use crate::tag::{check_bytes, split};
use crate::{Error, Kind, LanguageTag};
use alloc::string::String;
use alloc::vec::Vec;

/// A basic language range (RFC 4647 §2.1): `*`, or a language and any subtags
/// as `en`, `de-CH`, `zh-hant`. Held in lower case; matching ignores case.
/// Extended ranges (`de-*-DE`) are not read.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Range {
    Wildcard,
    Tags(String),
}

impl Range {
    pub fn parse(input: &str) -> Result<Range, Error> {
        if input == "*" {
            return Ok(Range::Wildcard);
        }
        check_bytes(input)?;
        let parts = split(input)?;
        if !parts[0].bytes().all(|b| b.is_ascii_alphabetic()) {
            return Err(Error::BadRange);
        }
        Ok(Range::Tags(input.to_ascii_lowercase()))
    }

    /// The range of a tag: its own text, in lower case.
    pub fn of(tag: &LanguageTag) -> Range {
        Range::Tags(tag.as_str().to_ascii_lowercase())
    }

    pub fn as_str(&self) -> &str {
        match self {
            Range::Wildcard => "*",
            Range::Tags(s) => s,
        }
    }
}

/// `text`, then `text` with its last subtag cut, and so on (RFC 4647 §3.4): a
/// subtag of one character left at the end after a cut is cut too, so
/// `zh-Hant-CN-x-private1` goes `zh-Hant-CN`, not `zh-Hant-CN-x`. Nothing is
/// returned for an empty cut (the one-letter `i` of `i-klingon`).
fn prefixes(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut cur = text;
    out.push(cur);
    loop {
        match cur.rfind('-') {
            None => break,
            Some(at) => cur = &cur[..at],
        }
        // A single character at the end is a singleton: cut it as well.
        while cur.len() >= 2 && cur.as_bytes()[cur.len() - 2] == b'-' {
            cur = &cur[..cur.len() - 2];
        }
        if cur.len() < 2 {
            break;
        }
        out.push(cur);
    }
    out
}

/// RFC 4647 §3.4 lookup: the first tag of `available` that a range in the
/// priority list, cut back a subtag at a time, equals (ignoring case). A
/// wildcard range is skipped, as the RFC says. `None` when nothing matches: the
/// caller's default is the answer then.
pub fn lookup<'a>(ranges: &[Range], available: &'a [LanguageTag]) -> Option<&'a LanguageTag> {
    for range in ranges {
        let Range::Tags(text) = range else { continue };
        for candidate in prefixes(text) {
            if let Some(tag) = available
                .iter()
                .find(|t| t.as_str().eq_ignore_ascii_case(candidate))
            {
                return Some(tag);
            }
        }
    }
    None
}

/// Whether `range` matches `tag` by basic filtering (RFC 4647 §3.3.1): equal
/// ignoring case, or a prefix of it that ends at a `-` (so `de` matches
/// `de-CH` but not `deva`); `*` matches every tag.
pub fn matches(range: &Range, tag: &LanguageTag) -> bool {
    let Range::Tags(text) = range else {
        return true;
    };
    let t = tag.as_str().as_bytes();
    let r = text.as_bytes();
    t.len() >= r.len()
        && t[..r.len()].eq_ignore_ascii_case(r)
        && (t.len() == r.len() || t[r.len()] == b'-')
}

/// RFC 4647 §3.3 basic filtering: every tag of `available` some range matches,
/// in the order of the ranges, each tag once.
pub fn filter<'a>(ranges: &[Range], available: &'a [LanguageTag]) -> Vec<&'a LanguageTag> {
    let mut taken = alloc::vec![false; available.len()];
    let mut out = Vec::new();
    for range in ranges {
        for (i, tag) in available.iter().enumerate() {
            if !taken[i] && matches(range, tag) {
                taken[i] = true;
                out.push(tag);
            }
        }
    }
    out
}

/// A tag and its fallbacks, most specific first: `zh-Hant-TW`, `zh-Hant`, `zh`.
/// A private-use tag has none; a grandfathered tag is cut like any other
/// (`en-GB-oed`, `en-GB`, `en`; `i-klingon` alone).
pub fn fallback_chain(tag: &LanguageTag) -> Vec<LanguageTag> {
    if tag.kind() == Kind::PrivateUse {
        return alloc::vec![tag.clone()];
    }
    let mut out = alloc::vec![tag.clone()];
    out.extend(
        prefixes(tag.as_str())
            .into_iter()
            .skip(1)
            .filter_map(|p| LanguageTag::parse(p).ok()),
    );
    out
}
