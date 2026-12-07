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
            if c.is_control() || invisible(c) {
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

/// Characters that draw nothing, or draw in another direction: Unicode's
/// format characters (category Cf), the line and paragraph separators, the
/// Hangul fillers, the combining grapheme joiner, the variation selectors
/// and the Egyptian hieroglyph format controls.
fn invisible(c: char) -> bool {
    matches!(u32::from(c),
        0x00AD | 0x034F | 0x0600..=0x0605 | 0x061C | 0x06DD | 0x070F | 0x0890..=0x0891
        | 0x08E2 | 0x115F | 0x1160 | 0x17B4 | 0x17B5 | 0x180B..=0x180F | 0x200B..=0x200F
        | 0x2028..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F | 0x3164 | 0xFE00..=0xFE0F | 0xFEFF
        | 0xFFA0 | 0xFFF9..=0xFFFB | 0x110BD | 0x110CD | 0x1BCA0..=0x1BCA3
        | 0x13430..=0x1343F | 0x1D173..=0x1D17A | 0xE0001 | 0xE0020..=0xE007F
        | 0xE0100..=0xE01EF)
}
