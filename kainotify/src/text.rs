//! Plain text out of whatever an app posted: nothing that draws nothing
//! (textsafe's one list, which holds the bidi controls, the zero-width and tag
//! characters and the fillers), no control characters, combining marks held to
//! [`MAX_MARKS`] a base, and a length cap counted in characters. The input is
//! read only as far as a bound on what is scanned, dropped characters
//! included, so a megabyte of nothing costs what a short text does.

use alloc::string::String;

/// Most combining marks kept after one base character.
pub const MAX_MARKS: usize = 2;
/// Most lines a body keeps.
pub const MAX_LINES: usize = 16;
/// Characters scanned, as a multiple of the cap.
pub const SCAN_FACTOR: usize = 4;

/// A combining mark of the blocks that stack over a letter.
fn mark(c: char) -> bool {
    matches!(u32::from(c),
        0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

/// A line break of any kind.
fn newline(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{0085}' | '\u{2028}' | '\u{2029}')
}

/// Counts what has been kept, and decides the next character.
struct Marks(usize);

impl Marks {
    /// Whether `c` may follow what is kept: a mark needs a base and its quota.
    fn allow(&mut self, c: char, have_base: bool) -> bool {
        if mark(c) {
            if !have_base || self.0 >= MAX_MARKS {
                return false;
            }
            self.0 += 1;
        } else {
            self.0 = 0;
        }
        true
    }
}

/// `text` as a title: one line (breaks and other controls dropped), nothing
/// that draws nothing, at most `cap` characters, and no more than
/// [`SCAN_FACTOR`] times that many looked at.
pub fn title(text: &str, cap: usize) -> String {
    let mut out = String::new();
    let (mut n, mut marks) = (0, Marks(0));
    for c in text.chars().take(cap.saturating_mul(SCAN_FACTOR)) {
        if n == cap {
            break;
        }
        if newline(c) || c.is_control() || textsafe::draws_nothing(c) || !marks.allow(c, n > 0) {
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
/// that many looked at.
pub fn body(text: &str, cap: usize) -> String {
    let mut out = String::new();
    let (mut n, mut lines, mut after_cr, mut marks) = (0, 1, false, Marks(0));
    for c in text.chars().take(cap.saturating_mul(SCAN_FACTOR)) {
        if n == cap {
            break;
        }
        let was_cr = after_cr;
        after_cr = c == '\r';
        // The line breaks come first: U+2028 and U+2029 are on textsafe's list.
        let c = if newline(c) {
            if c == '\n' && was_cr {
                continue;
            }
            if lines == MAX_LINES {
                break;
            }
            lines += 1;
            '\n'
        } else if c == '\t' {
            '\t'
        } else if c.is_control() || textsafe::draws_nothing(c) || !marks.allow(c, n > 0) {
            continue;
        } else {
            c
        };
        if c == '\n' || c == '\t' {
            marks.0 = 0;
        }
        out.push(c);
        n += 1;
    }
    out
}
