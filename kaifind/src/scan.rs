//! The scans: every occurrence of a query in the runs, in one pass, and the
//! occurrences of a longer query from those of a shorter.

use crate::{Match, Pos};
use alloc::vec;
use alloc::vec::Vec;

/// The lower-case of `c` that is one character: core's mapping, and for the one
/// character that lower-cases to two (U+0130, to `i` and a combining dot) its
/// first, as Unicode's simple mapping has it.
pub(crate) fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// A word character, for whole-word.
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// A combining mark of the blocks that sit on a letter: a match never splits one
/// from its base.
fn is_mark(c: char) -> bool {
    matches!(u32::from(c),
        0x0300..=0x036F | 0x0483..=0x0489 | 0x0591..=0x05BD | 0x05BF | 0x05C1..=0x05C2
        | 0x05C4..=0x05C5 | 0x05C7 | 0x0610..=0x061A | 0x064B..=0x065F | 0x0670
        | 0x06D6..=0x06DC | 0x06DF..=0x06E4 | 0x06E7..=0x06E8 | 0x06EA..=0x06ED
        | 0x0900..=0x0902 | 0x093A | 0x093C | 0x0941..=0x0948 | 0x094D | 0x0951..=0x0957
        | 0x0E31 | 0x0E34..=0x0E3A | 0x0E47..=0x0E4E | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF
        | 0x200D | 0x20D0..=0x20FF | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F)
}

/// Whether a raw occurrence may be a match: it is not split from a combining mark
/// on either side, and, for whole-word, a word edge of the query is a word edge
/// of the text.
fn accept(whole: bool, before: Option<char>, first: char, last: char, after: Option<char>) -> bool {
    if is_mark(first) && before.is_some() || after.is_some_and(is_mark) {
        return false;
    }
    if whole {
        if is_word(first) && before.is_some_and(is_word) {
            return false;
        }
        if is_word(last) && after.is_some_and(is_word) {
            return false;
        }
    }
    true
}

/// The characters of the runs from a place, each with its position.
pub(crate) struct Chars<'a> {
    runs: &'a [&'a str],
    run: usize,
    it: core::str::CharIndices<'a>,
    base: usize,
    u16: usize,
}

impl<'a> Chars<'a> {
    pub fn start(runs: &'a [&'a str]) -> Self {
        Chars {
            runs,
            run: 0,
            it: runs.first().copied().unwrap_or("").char_indices(),
            base: 0,
            u16: 0,
        }
    }

    /// From `at`, which came from these runs; `None` if it is not a character
    /// boundary of them (the text has changed).
    pub fn from(runs: &'a [&'a str], at: Pos) -> Option<Self> {
        let rest = runs.get(at.run)?.get(at.utf8..)?;
        Some(Chars {
            runs,
            run: at.run,
            it: rest.char_indices(),
            base: at.utf8,
            u16: at.utf16,
        })
    }
}

impl Iterator for Chars<'_> {
    type Item = (char, Pos);

    fn next(&mut self) -> Option<(char, Pos)> {
        loop {
            if let Some((i, c)) = self.it.next() {
                let pos = Pos {
                    run: self.run,
                    utf8: self.base + i,
                    utf16: self.u16,
                };
                self.u16 += c.len_utf16();
                return Some((c, pos));
            }
            self.run = self.run.saturating_add(1);
            self.it = self.runs.get(self.run)?.char_indices();
            self.base = 0;
            self.u16 = 0;
        }
    }
}

/// Where an occurrence starts, and the character before it (for the edges).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Cand {
    pub at: Pos,
    pub before: Option<char>,
}

/// What a scan found.
pub(crate) struct Found {
    pub matches: Vec<Match>,
    /// There were more than the cap, and the scan stopped.
    pub capped: bool,
    /// Every occurrence, overlapping ones too (what a longer query can come from).
    pub cands: Vec<Cand>,
    /// `cands` is every occurrence: it was not cut by its cap or by the scan stopping.
    pub complete: bool,
}

fn end_of(last: char, at: Pos) -> Pos {
    Pos {
        run: at.run,
        utf8: at.utf8 + last.len_utf8(),
        utf16: at.utf16 + last.len_utf16(),
    }
}

fn key(p: Pos) -> (usize, usize) {
    (p.run, p.utf8)
}

/// Every occurrence of `q` (already folded, not empty) in `runs`, and from them
/// the matches: left to right, not overlapping, the ones `accept` allows, at most
/// `max_matches` (one more and the scan stops with `capped`). Knuth-Morris-Pratt:
/// each character is looked at once, so the time is linear in the text; the memory
/// is the query's tables, a ring of its length, and the results.
pub(crate) fn scan(
    runs: &[&str],
    q: &[char],
    whole: bool,
    max_matches: usize,
    max_cands: usize,
) -> Found {
    let m = q.len();
    let mut fail = vec![0usize; m];
    let mut k = 0;
    for i in 1..m {
        while k > 0 && q[i] != q[k] {
            k = fail[k - 1];
        }
        if q[i] == q[k] {
            k += 1;
        }
        fail[i] = k;
    }
    let cap = m + 1;
    let mut ring = vec![('\0', Pos::default()); cap];
    let mut found = Found {
        matches: Vec::new(),
        capped: false,
        cands: Vec::new(),
        complete: true,
    };
    let (mut n, mut state) = (0usize, 0usize);
    let mut pending: Option<usize> = None;
    let mut last_end: Option<usize> = None;
    // Decides the occurrence ending at index `e`, `after` being what follows.
    // False when the scan should stop.
    let mut decide =
        |e: usize, after: Option<char>, ring: &[(char, Pos)], found: &mut Found| -> bool {
            let s = e + 1 - m;
            if last_end.is_some_and(|le| s <= le) {
                return true;
            }
            let (first, start) = ring[s % cap];
            let (last, at) = ring[e % cap];
            let before = (s > 0).then(|| ring[(s - 1) % cap].0);
            if !accept(whole, before, first, last, after) {
                return true;
            }
            if found.matches.len() >= max_matches {
                found.capped = true;
                found.complete = false;
                return false;
            }
            found.matches.push(Match {
                start,
                end: end_of(last, at),
            });
            last_end = Some(e);
            true
        };
    for (c, pos) in Chars::start(runs) {
        if let Some(e) = pending.take()
            && !decide(e, Some(c), &ring, &mut found)
        {
            return found;
        }
        let f = fold(c);
        if state == m {
            state = fail[m - 1];
        }
        while state > 0 && q[state] != f {
            state = fail[state - 1];
        }
        if q[state] == f {
            state += 1;
        }
        ring[n % cap] = (c, pos);
        n += 1;
        if state == m {
            pending = Some(n - 1);
            if found.cands.len() < max_cands {
                let s = n - m;
                found.cands.push(Cand {
                    at: ring[s % cap].1,
                    before: (s > 0).then(|| ring[(s - 1) % cap].0),
                });
            } else {
                found.complete = false;
            }
        }
    }
    if let Some(e) = pending {
        decide(e, None, &ring, &mut found);
    }
    found
}

/// The occurrences of `q` among the places in `prev` (every occurrence of a
/// prefix of `q`), and from them the matches, by the same rules as [`scan`].
/// `None` if a place no longer names a character of the runs.
pub(crate) fn refine(
    runs: &[&str],
    prev: &[Cand],
    q: &[char],
    whole: bool,
    max_matches: usize,
) -> Option<Found> {
    let mut found = Found {
        matches: Vec::new(),
        capped: false,
        cands: Vec::new(),
        complete: true,
    };
    let mut last_end: Option<Pos> = None;
    'cands: for cand in prev {
        let mut it = Chars::from(runs, cand.at)?;
        let mut first = None;
        let mut last = None;
        for &qc in q {
            let Some((c, pos)) = it.next() else {
                continue 'cands;
            };
            if fold(c) != qc {
                continue 'cands;
            }
            first.get_or_insert(c);
            last = Some((c, pos));
        }
        let (Some(first), Some((last, at))) = (first, last) else {
            continue;
        };
        found.cands.push(*cand);
        if last_end.is_some_and(|le| key(cand.at) < key(le)) {
            continue;
        }
        let after = it.next().map(|(c, _)| c);
        if !accept(whole, cand.before, first, last, after) {
            continue;
        }
        if found.matches.len() >= max_matches {
            found.capped = true;
            found.complete = false;
            return Some(found);
        }
        let end = end_of(last, at);
        found.matches.push(Match {
            start: cand.at,
            end,
        });
        last_end = Some(end);
    }
    Some(found)
}
