//! Text from a file that is shown to a person.

use alloc::string::String;

/// `bytes` as text to show: read as UTF-8 (a bad sequence is U+FFFD), with the
/// control characters, the bidirectional controls and every other character
/// that draws nothing taken out (`track\u{202E}fdp.exe` would read as
/// `trackexe.pdf`), white space at the ends trimmed, and at most `max` bytes
/// kept (on a character boundary). Only what is kept is allocated.
pub fn clean_text(bytes: &[u8], max: usize) -> String {
    let mut out = String::new();
    'chunks: for chunk in bytes.utf8_chunks() {
        let bad = (!chunk.invalid().is_empty()).then_some('\u{fffd}');
        for c in chunk.valid().chars().chain(bad) {
            if c.is_control() || textsafe::draws_nothing(c) {
                continue;
            }
            if out.len() + c.len_utf8() > max {
                break 'chunks;
            }
            out.push(c);
        }
    }
    let kept = out.trim();
    if kept.len() == out.len() {
        out
    } else {
        String::from(kept)
    }
}
