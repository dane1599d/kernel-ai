//! Plain text out of whatever an app posted: nothing that draws nothing
//! (textsafe's one list, which holds the bidi controls, the zero-width and tag
//! characters and the fillers), no control characters, combining marks held to
//! [`MAX_MARKS`] a base, and a length cap counted in characters. The input is
//! read only as far as a bound on what is scanned, dropped characters
//! included, so a megabyte of nothing costs what a short text does.

use alloc::string::String;

/// Most combining marks kept after one base character. Three covers what
/// ordinary text stacks (a Vietnamese letter in decomposed form has two, a Thai
/// consonant with a vowel and a tone mark has two, a Hebrew letter with a
/// dagesh, a vowel and a cantillation mark has three); text in NFC has no more
/// than that, and a pile past it is what is cut.
pub const MAX_MARKS: usize = 3;
/// Most lines a body keeps.
pub const MAX_LINES: usize = 16;
/// Characters scanned, as a multiple of the cap.
pub const SCAN_FACTOR: usize = 4;

/// A combining mark (category Mn) of the blocks that stack over or under a
/// letter: the general combining blocks, and the common marks of Hebrew,
/// Arabic, Devanagari and Thai. Marks of scripts not listed here are not
/// counted, so they are not limited either (the length cap and the scan bound
/// still hold); the list is the ranges below, not all of Unicode's Mn.
fn mark(c: char) -> bool {
    matches!(u32::from(c),
        0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F
        // Hebrew points and cantillation.
        | 0x0591..=0x05BD | 0x05BF | 0x05C1..=0x05C2 | 0x05C4..=0x05C5 | 0x05C7
        // Arabic marks (the prepended ones are not Mn and are dropped anyway).
        | 0x064B..=0x065F | 0x0670 | 0x06D6..=0x06DC | 0x06DF..=0x06E4 | 0x06E7..=0x06E8
        | 0x06EA..=0x06ED
        // Devanagari.
        | 0x0900..=0x0902 | 0x093A | 0x093C | 0x0941..=0x0948 | 0x094D | 0x0951..=0x0957
        | 0x0962..=0x0963
        // Thai.
        | 0x0E31 | 0x0E34..=0x0E3A | 0x0E47..=0x0E4E)
}

/// A line break of any kind.
fn newline(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{0085}' | '\u{2028}' | '\u{2029}')
}

/// Counts what has been kept, and decides the next character.
struct Marks {
    run: usize,
    /// Whether a base character was kept since the last line break or tab: a
    /// mark right after a break would attach to nothing.
    base: bool,
}

impl Marks {
    fn new() -> Self {
        Marks {
            run: 0,
            base: false,
        }
    }

    /// Whether `c` may follow what is kept: a mark needs a base and its quota.
    fn allow(&mut self, c: char) -> bool {
        if mark(c) {
            if !self.base || self.run >= MAX_MARKS {
                return false;
            }
            self.run += 1;
        } else {
            self.run = 0;
            self.base = true;
        }
        true
    }

    /// A break or tab was kept: nothing to attach a mark to now.
    fn reset(&mut self) {
        self.run = 0;
        self.base = false;
    }
}

/// `text` as a title: one line (a line break or a tab becomes a space, never
/// two in a row or first; other controls are dropped), nothing that draws
/// nothing, at most `cap` characters, and no more than [`SCAN_FACTOR`] times
/// that many looked at.
pub fn title(text: &str, cap: usize) -> String {
    let mut out = String::new();
    let (mut n, mut marks) = (0, Marks::new());
    for c in text.chars().take(cap.saturating_mul(SCAN_FACTOR)) {
        if n == cap {
            break;
        }
        if newline(c) || c == '\t' {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
                n += 1;
                marks.reset();
            }
            continue;
        }
        if c.is_control() || textsafe::draws_nothing(c) || !marks.allow(c) {
            continue;
        }
        out.push(c);
        n += 1;
    }
    out
}

/// `text` as a body: line breaks kept as LF (CR LF and a lone CR are one) up to
/// [`MAX_LINES`] lines, tabs kept, other controls and what draws nothing
/// dropped, at most `cap` characters, and no more than [`SCAN_FACTOR`] times
/// that many looked at. A character that is dropped does not come between a CR
/// and its LF.
pub fn body(text: &str, cap: usize) -> String {
    let mut out = String::new();
    let (mut n, mut lines, mut after_cr, mut marks) = (0, 1, false, Marks::new());
    for c in text.chars().take(cap.saturating_mul(SCAN_FACTOR)) {
        if n == cap {
            break;
        }
        // The line breaks come first: U+2028 and U+2029 are on textsafe's list.
        let c = if newline(c) {
            if c == '\n' && after_cr {
                after_cr = false;
                continue;
            }
            if lines == MAX_LINES {
                break;
            }
            lines += 1;
            after_cr = c == '\r';
            marks.reset();
            '\n'
        } else if c == '\t' {
            after_cr = false;
            marks.reset();
            '\t'
        } else if c.is_control() || textsafe::draws_nothing(c) || !marks.allow(c) {
            // Dropped: it is not there, so it changes nothing about a CR before it.
            continue;
        } else {
            after_cr = false;
            c
        };
        out.push(c);
        n += 1;
    }
    out
}
