//! Text from a server (a realm, an error description) made safe to show.

use alloc::string::String;

/// The longest text shown, in characters.
pub const MAX_SHOWN: usize = 100;

/// `text` without control, bidirectional, zero-width or other invisible
/// formatting characters (a realm of `"Bank\u{202E}..."` would read
/// backwards), at most [`MAX_SHOWN`] characters.
///
/// The table follows kaimail's `is_format` (`mime.rs`), with the variation
/// selectors and further format characters added; it is kept here because that
/// function is private to kaimail, and should be shared once it is public.
pub fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() && !is_invisible(*c))
        .take(MAX_SHOWN)
        .collect()
}

/// Characters that draw nothing, or draw in another direction.
pub fn is_invisible(c: char) -> bool {
    matches!(u32::from(c),
        0x00AD | 0x034F | 0x0600..=0x0605 | 0x061C | 0x06DD | 0x070F | 0x0890..=0x0891 | 0x08E2
        | 0x115F..=0x1160 | 0x17B4..=0x17B5 | 0x180B..=0x180F | 0x200B..=0x200F
        | 0x2028..=0x202E | 0x2060..=0x206F | 0x3164 | 0xFE00..=0xFE0F | 0xFEFF
        | 0xFFA0 | 0xFFF9..=0xFFFB | 0x110BD | 0x110CD | 0x13430..=0x1343F
        | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0001 | 0xE0020..=0xE007F
        | 0xE0100..=0xE01EF)
}
