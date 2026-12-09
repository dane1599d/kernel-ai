//! The Hangul 2-set input method. Feed it keys; after each it says what to
//! commit to the text and what to show as the preedit (the syllable being
//! made). See [`Ime`].

#![no_std]

#[cfg(test)]
extern crate std;

pub mod jamo;

use jamo::{compound_vowel, double_final, is_consonant, is_vowel, syllable, t_index};

/// A short piece of text, kept in the value (a syllable or two), so the whole
/// method asks for no memory.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Text {
    buf: [u8; 8],
    len: u8,
}

impl Text {
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len as usize]).unwrap_or("")
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn push(&mut self, c: char) {
        let at = self.len as usize;
        if at + c.len_utf8() <= self.buf.len() {
            c.encode_utf8(&mut self.buf[at..]);
            self.len += c.len_utf8() as u8;
        }
    }
}

impl core::fmt::Debug for Text {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(self.as_str(), f)
    }
}

impl PartialEq<&str> for Text {
    fn eq(&self, o: &&str) -> bool {
        self.as_str() == *o
    }
}

/// What a key or a backspace did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Step {
    /// Text now final: insert it. At most two syllables.
    pub commit: Text,
    /// What the syllable being made looks like now (empty when there is none).
    pub preedit: Text,
    /// Whether the method used the key. A key it did not (not a jamo key; a
    /// backspace with nothing being made) is the caller's to act on, after
    /// inserting `commit`.
    pub handled: bool,
}

/// At most: initial, two vowels, two finals.
const MAX_JAMO: usize = 5;

/// The method's state: the jamo of the syllable being made.
#[derive(Clone, Copy, Debug, Default)]
pub struct Ime {
    seq: [char; MAX_JAMO],
    n: usize,
}

/// A run of jamo as initial, vowels and finals.
struct Parts<'a> {
    l: Option<char>,
    v: &'a [char],
    t: &'a [char],
}

fn parts(seq: &[char]) -> Parts<'_> {
    let (l, rest) = match seq.split_first() {
        Some((&c, rest)) if is_consonant(c) => (Some(c), rest),
        _ => (None, seq),
    };
    let nv = rest.iter().take_while(|&&c| is_vowel(c)).count();
    Parts {
        l,
        v: &rest[..nv],
        t: &rest[nv..],
    }
}

/// The text of a run of jamo: a syllable, or a bare jamo when there is no
/// initial or no vowel.
fn render(seq: &[char]) -> Option<char> {
    let p = parts(seq);
    let vowel = match p.v {
        [] => None,
        [a] => Some(*a),
        [a, b] => compound_vowel(*a, *b),
        _ => None,
    };
    match (p.l, vowel) {
        (Some(l), None) => Some(l),
        (None, Some(v)) => Some(v),
        (Some(l), Some(v)) => {
            let t = match p.t {
                [] => None,
                [a] => Some(*a),
                [a, b] => Some(double_final(*a, *b)?),
                _ => return None,
            };
            syllable(l, v, t)
        }
        (None, None) => None,
    }
}

impl Ime {
    pub const fn new() -> Self {
        Ime {
            seq: ['\0'; MAX_JAMO],
            n: 0,
        }
    }

    /// The syllable being made.
    pub fn preedit(&self) -> Text {
        let mut t = Text::default();
        if let Some(c) = render(&self.seq[..self.n]) {
            t.push(c);
        }
        t
    }

    /// Commits the first `keep` jamo and starts the next syllable from `then`.
    fn split(&mut self, keep: usize, then: &[char]) -> Text {
        let mut out = Text::default();
        if let Some(c) = render(&self.seq[..keep]) {
            out.push(c);
        }
        self.n = 0;
        for &c in then {
            self.seq[self.n] = c;
            self.n += 1;
        }
        out
    }

    fn step(&self, commit: Text) -> Step {
        Step {
            commit,
            preedit: self.preedit(),
            handled: true,
        }
    }

    /// A letter key, with Shift down or not (an upper-case letter counts as
    /// Shift). A jamo key is handled; any other flushes the syllable and is left
    /// to the caller, who inserts `commit` first and then the key.
    pub fn key(&mut self, key: char, shift: bool) -> Step {
        let Some(j) = jamo::key_jamo(key, shift) else {
            let commit = self.take();
            return Step {
                commit,
                preedit: Text::default(),
                handled: false,
            };
        };
        let n = self.n;
        let (l, nv, nt) = {
            let p = parts(&self.seq[..n]);
            (p.l.is_some(), p.v.len(), p.t.len())
        };
        let commit = if is_vowel(j) {
            self.vowel(j, l, nv, nt)
        } else {
            self.consonant(j, l, nv, nt)
        };
        self.step(commit)
    }

    fn push(&mut self, j: char) {
        self.seq[self.n] = j;
        self.n += 1;
    }

    fn consonant(&mut self, j: char, l: bool, nv: usize, nt: usize) -> Text {
        let n = self.n;
        match (l, nv, nt) {
            (false, 0, _) => {
                self.push(j);
                Text::default()
            }
            // A bare vowel, a lone initial, or a syllable that cannot take it.
            (false, _, _) | (true, 0, _) | (true, _, 2) => self.split(n, &[j]),
            (true, _, 0) => {
                if t_index(j).is_some() {
                    self.push(j);
                    Text::default()
                } else {
                    self.split(n, &[j])
                }
            }
            (true, _, _) => {
                if double_final(self.seq[n - 1], j).is_some() {
                    self.push(j);
                    Text::default()
                } else {
                    self.split(n, &[j])
                }
            }
        }
    }

    fn vowel(&mut self, j: char, l: bool, nv: usize, nt: usize) -> Text {
        let n = self.n;
        match (l, nv, nt) {
            (_, 0, _) if n == 0 || (l && n == 1) => {
                self.push(j);
                Text::default()
            }
            (_, 1, 0) => {
                if compound_vowel(self.seq[n - 1], j).is_some() {
                    self.push(j);
                    Text::default()
                } else {
                    self.split(n, &[j])
                }
            }
            // The last final consonant moves to the next syllable, to start it.
            (true, _, 1 | 2) => {
                let moved = self.seq[n - 1];
                self.split(n - 1, &[moved, j])
            }
            _ => self.split(n, &[j]),
        }
    }

    /// Takes the syllable being made out as text, leaving nothing.
    fn take(&mut self) -> Text {
        self.split(self.n, &[])
    }

    /// Backspace: takes the last jamo off the syllable being made. Not handled
    /// when nothing is being made (the caller deletes a character).
    pub fn backspace(&mut self) -> Step {
        if self.n == 0 {
            return Step::default();
        }
        self.n -= 1;
        self.step(Text::default())
    }

    /// The text field lost focus, or Enter or Esc came: what is being made
    /// becomes text as it stands.
    pub fn commit(&mut self) -> Step {
        let c = self.take();
        Step {
            commit: c,
            preedit: Text::default(),
            handled: !c.is_empty(),
        }
    }

    /// Drops what is being made without committing it.
    pub fn reset(&mut self) {
        self.n = 0;
    }
}
