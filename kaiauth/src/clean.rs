//! Text from a server (a realm, an error description) made safe to show.

use alloc::string::String;

/// The longest text shown, in characters.
pub const MAX_SHOWN: usize = 100;

/// `text` without control characters or any character that draws nothing or
/// reorders what is drawn around it (a realm of `"Bank\u{202E}..."` would
/// read backwards), at most [`MAX_SHOWN`] characters.
///
/// The characters dropped are textsafe's shared list,
/// [`textsafe::draws_nothing`], which every display filter checks.
pub fn clean(text: &str) -> String {
    text.chars()
        .filter(|&c| !c.is_control() && !textsafe::draws_nothing(c))
        .take(MAX_SHOWN)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first and last character of each range in textsafe's list.
    const ENDS: [u32; 52] = [
        0x00AD, 0x00AD, 0x034F, 0x034F, 0x0600, 0x0605, 0x061C, 0x061C, 0x06DD, 0x06DD, 0x070F,
        0x070F, 0x0890, 0x0891, 0x08E2, 0x08E2, 0x115F, 0x1160, 0x17B4, 0x17B5, 0x180B, 0x180F,
        0x200B, 0x200F, 0x2028, 0x202E, 0x2060, 0x206F, 0x3164, 0x3164, 0xFE00, 0xFE0F, 0xFEFF,
        0xFEFF, 0xFFA0, 0xFFA0, 0xFFF0, 0xFFF8, 0xFFF9, 0xFFFB, 0x110BD, 0x110BD, 0x110CD, 0x110CD,
        0x13430, 0x1343F, 0x1BCA0, 0x1BCA3, 0x1D173, 0x1D17A, 0xE0000, 0xE0FFF,
    ];

    #[test]
    fn clean_drops_every_end_of_the_shared_list() {
        for code in ENDS {
            let c = char::from_u32(code).unwrap();
            let text: String = ['a', c, 'b'].into_iter().collect();
            assert_eq!(clean(&text), "ab", "U+{code:04X}");
        }
        assert_eq!(clean("Bank\u{202E}lapyap"), "Banklapyap");
    }

    #[test]
    fn clean_keeps_ordinary_text() {
        for text in [
            "Example Realm",
            "café über naïve",
            "日本語のレルム",
            "مرحبا ١٢٣",
        ] {
            assert_eq!(clean(text), text);
        }
        // The Arabic number sign U+0600 is drawn by a font as a sign over the
        // digits after it, so a whole-text check (kaimem's memories) keeps
        // such text; but a shown string drops it with the rest of the list,
        // and the letters and digits around it are kept.
        assert_eq!(clean("رقم \u{0600}١٢٣"), "رقم ١٢٣");
    }

    #[test]
    fn clean_still_cuts_at_max_shown_characters_after_dropping() {
        let text: String = core::iter::repeat_n("\u{200B}é", MAX_SHOWN + 5).collect();
        let shown = clean(&text);
        assert_eq!(shown.chars().count(), MAX_SHOWN);
        assert!(shown.chars().all(|c| c == 'é'));
    }
}
