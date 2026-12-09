//! Plain text out of whatever an app posted: no bidirectional controls, no
//! control characters, and a length cap counted in characters. The input is
//! read only as far as the cap needs, so a megabyte of body costs the cap.

use alloc::string::String;

/// A control that reorders or hides what is around it (the embeddings,
/// overrides, isolates and marks, and the Arabic letter mark).
fn bidi(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}')
}

/// A line break of any kind.
fn newline(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{0085}' | '\u{2028}' | '\u{2029}')
}

/// `text` as a title: one line (breaks and other controls dropped), no bidi
/// controls, at most `cap` characters.
pub fn title(text: &str, cap: usize) -> String {
    let mut out = String::new();
    let mut n = 0;
    for c in text.chars() {
        if n == cap {
            break;
        }
        if bidi(c) || newline(c) || c.is_control() {
            continue;
        }
        out.push(c);
        n += 1;
    }
    out
}

/// `text` as a body: line breaks kept as LF (CR LF and a lone CR are one), tabs
/// kept, other controls and bidi controls dropped, at most `cap` characters.
pub fn body(text: &str, cap: usize) -> String {
    let mut out = String::new();
    let mut n = 0;
    let mut after_cr = false;
    for c in text.chars() {
        if n == cap {
            break;
        }
        let was_cr = after_cr;
        after_cr = c == '\r';
        let c = match c {
            '\n' if was_cr => continue,
            '\r' | '\n' | '\u{0085}' | '\u{2028}' | '\u{2029}' => '\n',
            '\t' => '\t',
            c if bidi(c) || c.is_control() => continue,
            c => c,
        };
        out.push(c);
        n += 1;
    }
    out
}
