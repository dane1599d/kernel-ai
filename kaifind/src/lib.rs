//! Find across text runs: [`Finder`].
//!
//! The runs are the caller's strings, in reading order and read as one text with
//! nothing between them, so a match may run from one into the next; a run of no
//! length is nothing.
//!
//! What matches:
//!
//! * Case is folded one character to one: `char::to_lowercase`, and for U+0130
//!   (`İ`, which lower-cases to two) its first, `i`. That is Unicode's simple
//!   mapping, with no data files and no full folding: `ß` does not match `ss`
//!   nor `SS`, final sigma `ς` is its own letter, and `ǅ` is lower-cased `ǆ`.
//! * Matches do not overlap (`aa` in `aaaa` is two), and go left to right.
//! * A match does not split a combining mark from its base: one that begins with
//!   a mark after a character, or is followed by one, is not a match. So `e` finds
//!   `e` and not the first half of `é` written `e` + U+0301, and a mark cannot be
//!   searched for alone.
//! * Whole-word: where the query begins (ends) with a word character
//!   (alphanumeric or `_`), the text before (after) the match must not be one.
//!
//! Positions are in UTF-8 bytes and in UTF-16 units of the run (the DOM's).
//! Rust strings hold no lone surrogate: a caller converting from UTF-16 has a
//! U+FFFD there, which is one unit and which a query of U+FFFD finds.
//!
//! Caps: [`MAX_QUERY`] characters of query ([`Error::QueryTooLong`]), and
//! [`MAX_MATCHES`] matches: past it the scan stops and the count reads "1000+".

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod scan;

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use scan::{Cand, fold};

/// Most characters in a query.
pub const MAX_QUERY: usize = 256;
/// Most matches kept; one more and the count says "1000+".
pub const MAX_MATCHES: usize = 1000;
/// Most occurrences kept for refining a query (a longer query reads these, not
/// the text); past it the next refinement reads the text again.
pub const MAX_CANDIDATES: usize = 4096;

/// A place in the runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pos {
    /// Which run.
    pub run: usize,
    /// Bytes into the run.
    pub utf8: usize,
    /// UTF-16 units into the run.
    pub utf16: usize,
}

/// A match: from `start` to `end`, which is the end of its last character in that
/// character's run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Match {
    pub start: Pos,
    pub end: Pos,
}

/// Why a find was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Over [`MAX_QUERY`] characters.
    QueryTooLong,
}

/// "3 of 12", and "3 of 1000+" past the cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Count {
    /// The current match, counting from 1; 0 for none.
    pub current: usize,
    pub total: usize,
    /// More than `total` exist.
    pub capped: bool,
}

impl fmt::Display for Count {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} of {}{}",
            self.current,
            self.total,
            if self.capped { "+" } else { "" }
        )
    }
}

/// A find in progress.
#[derive(Clone, Debug, Default)]
pub struct Finder {
    whole_word: bool,
    /// The query as folded, for telling whether a new one extends it.
    folded: Vec<char>,
    matches: Vec<Match>,
    capped: bool,
    current: Option<usize>,
    cands: Vec<Cand>,
    /// `cands` is all the occurrences of `folded` in the text it was found in.
    cands_ok: bool,
    /// The text's size when found, to notice a change the caller forgot.
    text_len: usize,
}

fn text_len(runs: &[&str]) -> usize {
    runs.iter().map(|r| r.len()).sum::<usize>() ^ (runs.len() << 40)
}

impl Finder {
    pub fn new() -> Finder {
        Finder::default()
    }

    /// Whole-word on or off. Takes effect at the next [`Finder::find`].
    pub fn set_whole_word(&mut self, on: bool) {
        if self.whole_word != on {
            self.whole_word = on;
            self.cands_ok = false;
        }
    }

    /// The text has changed: the next find reads it all again.
    pub fn invalidate(&mut self) {
        self.cands_ok = false;
    }

    /// Finds `query` in `runs`. A query that extends the last one (same options,
    /// the same text) is worked out from that one's occurrences without reading the
    /// text again, so typing is not a scan a character. An empty query finds
    /// nothing. The current match is the first at or after the old current one,
    /// else the first.
    pub fn find(&mut self, runs: &[&str], query: &str) -> Result<(), Error> {
        if query.chars().count() > MAX_QUERY {
            return Err(Error::QueryTooLong);
        }
        let q: Vec<char> = query.chars().map(fold).collect();
        let keep = self
            .current
            .and_then(|i| self.matches.get(i))
            .map(|m| m.start);
        let same_text = self.text_len == text_len(runs);
        let found = if q.is_empty() {
            None
        } else if self.cands_ok
            && same_text
            && q.len() > self.folded.len()
            && q.starts_with(&self.folded)
        {
            // A place that no longer names a character: read the text again.
            scan::refine(runs, &self.cands, &q, self.whole_word, MAX_MATCHES).or_else(|| {
                Some(scan::scan(
                    runs,
                    &q,
                    self.whole_word,
                    MAX_MATCHES,
                    MAX_CANDIDATES,
                ))
            })
        } else {
            Some(scan::scan(
                runs,
                &q,
                self.whole_word,
                MAX_MATCHES,
                MAX_CANDIDATES,
            ))
        };
        self.text_len = text_len(runs);
        self.folded = q;
        match found {
            None => {
                self.matches.clear();
                self.cands.clear();
                self.capped = false;
                self.cands_ok = false;
            }
            Some(f) => {
                self.matches = f.matches;
                self.capped = f.capped;
                self.cands = f.cands;
                self.cands_ok = f.complete;
            }
        }
        self.current = if self.matches.is_empty() {
            None
        } else {
            let at = keep.map_or(0, |k| {
                self.matches
                    .iter()
                    .position(|m| (m.start.run, m.start.utf8) >= (k.run, k.utf8))
                    .unwrap_or(0)
            });
            Some(at)
        };
        Ok(())
    }

    /// The matches, left to right; at most [`MAX_MATCHES`].
    pub fn matches(&self) -> &[Match] {
        &self.matches
    }

    pub fn current(&self) -> Option<&Match> {
        self.current.and_then(|i| self.matches.get(i))
    }

    /// The next match, wrapping from the last to the first; the first when none
    /// is current.
    pub fn next_match(&mut self) -> Option<&Match> {
        let n = self.matches.len();
        self.current = (n > 0).then(|| self.current.map_or(0, |i| (i + 1) % n));
        self.current()
    }

    /// The previous match, wrapping from the first to the last; the last when
    /// none is current.
    pub fn prev_match(&mut self) -> Option<&Match> {
        let n = self.matches.len();
        self.current = (n > 0).then(|| self.current.map_or(n - 1, |i| (i + n - 1) % n));
        self.current()
    }

    /// Makes current the first match at or after `run`, `utf8` (the selection, or
    /// the top of the view); the first when none is.
    pub fn jump_to(&mut self, run: usize, utf8: usize) -> Option<&Match> {
        self.current = (!self.matches.is_empty()).then(|| {
            self.matches
                .iter()
                .position(|m| (m.start.run, m.start.utf8) >= (run, utf8))
                .unwrap_or(0)
        });
        self.current()
    }

    /// "3 of 12".
    pub fn count(&self) -> Count {
        Count {
            current: self.current.map_or(0, |i| i + 1),
            total: self.matches.len(),
            capped: self.capped,
        }
    }

    /// The count as text: "3 of 12", "3 of 1000+".
    pub fn label(&self) -> String {
        alloc::format!("{}", self.count())
    }
}
