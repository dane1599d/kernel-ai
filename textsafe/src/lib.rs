//! textsafe: the characters that draw nothing.
//!
//! [`draws_nothing`] is the one list every display filter checks, so a
//! character that hides text, or reorders the text around it, is caught the
//! same way wherever text from outside is shown. [`prepended_mark`] names the
//! few in it that a font does draw, as a sign over the digits or letters that
//! follow: a filter of shown text drops them, but a check that refuses a whole
//! text (kaimem's memories, kaipkg's manifest fields, Settings' names) lets
//! them be, so Arabic text with a number sign is still kept.

#![no_std]

/// Whether `c` draws nothing, or reorders what is drawn around it:
///
/// - U+00AD soft hyphen, U+034F combining grapheme joiner, U+061C Arabic
///   letter mark;
/// - U+0600..U+0605, U+06DD, U+070F, U+0890..U+0891, U+08E2, U+110BD,
///   U+110CD: the prepended concatenation marks ([`prepended_mark`]);
/// - U+115F, U+1160, U+3164, U+FFA0: the Hangul fillers;
/// - U+17B4..U+17B5: the Khmer inherent vowels;
/// - U+180B..U+180F: the Mongolian free variation selectors and vowel
///   separator;
/// - U+200B..U+200F: zero-width space, joiners and the direction marks;
/// - U+2028..U+202E: the line and paragraph separators and the bidirectional
///   embeddings and overrides;
/// - U+2060..U+206F: word joiner, invisible operators, the bidirectional
///   isolates and the deprecated format characters (U+2065 unassigned);
/// - U+FE00..U+FE0F: the variation selectors;
/// - U+FEFF: zero-width no-break space (the byte-order mark);
/// - U+FFF0..U+FFF8: unassigned, ignorable by default;
/// - U+FFF9..U+FFFB: the interlinear annotation characters;
/// - U+13430..U+1343F: the Egyptian hieroglyph format controls;
/// - U+1BCA0..U+1BCA3: the shorthand format controls;
/// - U+1D173..U+1D17A: the musical symbol format controls;
/// - U+E0000..U+E0FFF: the tag characters, the variation selectors
///   supplement, and the rest of the plane's ignorable block.
pub fn draws_nothing(c: char) -> bool {
    matches!(u32::from(c),
        0x00AD | 0x034F | 0x061C
        | 0x0600..=0x0605 | 0x06DD | 0x070F | 0x0890..=0x0891 | 0x08E2 | 0x110BD | 0x110CD
        | 0x115F | 0x1160 | 0x3164 | 0xFFA0
        | 0x17B4..=0x17B5
        | 0x180B..=0x180F
        | 0x200B..=0x200F
        | 0x2028..=0x202E
        | 0x2060..=0x206F
        | 0xFE00..=0xFE0F
        | 0xFEFF
        | 0xFFF0..=0xFFF8
        | 0xFFF9..=0xFFFB
        | 0x13430..=0x1343F
        | 0x1BCA0..=0x1BCA3
        | 0x1D173..=0x1D17A
        | 0xE0000..=0xE0FFF)
}

/// Whether `c` is a prepended concatenation mark: a format character a font
/// draws as a sign spanning what follows it: the digits after the Arabic
/// number sign U+0600 and its kin and the Kaithi number signs, the letters
/// after the Syriac abbreviation mark U+070F.
/// Each is in [`draws_nothing`], as a shown name or row drops it; a check that
/// would refuse a whole text for one leaves these out.
pub fn prepended_mark(c: char) -> bool {
    matches!(u32::from(c),
        0x0600..=0x0605 | 0x06DD | 0x070F | 0x0890..=0x0891 | 0x08E2 | 0x110BD | 0x110CD)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(code: u32) -> char {
        char::from_u32(code).unwrap()
    }

    /// Each range's ends are in, and the characters either side are not.
    #[test]
    fn every_ranges_ends_draw_nothing_and_their_neighbours_draw() {
        let ranges: [(u32, u32); 26] = [
            (0x00AD, 0x00AD),
            (0x034F, 0x034F),
            (0x0600, 0x0605),
            (0x061C, 0x061C),
            (0x06DD, 0x06DD),
            (0x070F, 0x070F),
            (0x0890, 0x0891),
            (0x08E2, 0x08E2),
            (0x115F, 0x1160),
            (0x17B4, 0x17B5),
            (0x180B, 0x180F),
            (0x200B, 0x200F),
            (0x2028, 0x202E),
            (0x2060, 0x206F),
            (0x3164, 0x3164),
            (0xFE00, 0xFE0F),
            (0xFEFF, 0xFEFF),
            (0xFFA0, 0xFFA0),
            (0xFFF0, 0xFFF8),
            (0xFFF9, 0xFFFB),
            (0x110BD, 0x110BD),
            (0x110CD, 0x110CD),
            (0x13430, 0x1343F),
            (0x1BCA0, 0x1BCA3),
            (0x1D173, 0x1D17A),
            (0xE0000, 0xE0FFF),
        ];
        for (first, last) in ranges {
            assert!(draws_nothing(ch(first)), "U+{first:04X}");
            assert!(draws_nothing(ch(last)), "U+{last:04X}");
        }
        for drawn in [
            0x00AC, 0x00AE, 0x034E, 0x0350, 0x05FF, 0x0606, 0x061B, 0x061D, 0x115E, 0x1161, 0x17B3,
            0x17B6, 0x180A, 0x1810, 0x200A, 0x2010, 0x2027, 0x202F, 0x205F, 0x2070, 0x3163, 0x3165,
            0xFDFF, 0xFE10, 0xFEFE, 0xFF00, 0xFF9F, 0xFFA1, 0xFFEF, 0xFFFC, 0x1342F, 0x13440,
            0x1BC9F, 0x1BCA4, 0x1D172, 0x1D17B, 0xDFFFF, 0xE1000,
            // Either side of the lone prepended marks.
            0x06DC, 0x06DE, 0x070E, 0x0710, 0x088F, 0x0892, 0x08E1, 0x08E3, 0x110BC, 0x110BE,
            0x110CC, 0x110CE,
        ] {
            assert!(!draws_nothing(ch(drawn)), "U+{drawn:04X}");
        }
        for c in ['a', ' ', 'é', '\u{4E00}', '\u{1F600}'] {
            assert!(!draws_nothing(c), "{c:?}");
        }
    }

    /// The prepended marks are exactly these 13 characters, each in the list.
    #[test]
    fn the_prepended_marks_are_the_drawn_ones_in_the_list() {
        const MARKS: [u32; 13] = [
            0x0600, 0x0601, 0x0602, 0x0603, 0x0604, 0x0605, 0x06DD, 0x070F, 0x0890, 0x0891, 0x08E2,
            0x110BD, 0x110CD,
        ];
        for c in (0..=0x10FFFF).filter_map(char::from_u32) {
            let mark = prepended_mark(c);
            assert_eq!(mark, MARKS.contains(&u32::from(c)), "{c:?}");
            assert!(!mark || draws_nothing(c), "{c:?}");
        }
    }
}
