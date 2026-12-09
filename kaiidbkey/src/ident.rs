//! The identifier rule of key paths: ECMAScript's IdentifierName, read on code
//! points, without the `\u` escape form.
//!
//! ASCII is exact: `$`, `_` and letters start one, and digits may follow.
//! Past ASCII, ID_Start is taken as Unicode's Alphabetic property (what `core`
//! carries) plus Other_ID_Start, and ID_Continue as that plus digits (Numeric),
//! ZWNJ and ZWJ, connector punctuation, Other_ID_Continue and the combining
//! marks in [`CONTINUE`]. Characters known to be neither (the Pattern_Syntax
//! letter U+2E2F, enclosed letters, and the common superscript, fraction and
//! circled numbers) are in [`NOT_IDENTIFIER`]. Without a full table this
//! differs from the standard at its edges: a combining vowel sign may start an
//! identifier, a few rare numbers (No) may continue one, and a mark outside
//! the table may not.

/// Inclusive code point ranges, sorted and apart.
type Table = &'static [(u32, u32)];

fn has(table: Table, c: char) -> bool {
    let c = u32::from(c);
    table
        .binary_search_by(|&(lo, hi)| {
            if hi < c {
                core::cmp::Ordering::Less
            } else if lo > c {
                core::cmp::Ordering::Greater
            } else {
                core::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// Other_ID_Start: in ID_Start though not letters.
pub(crate) const OTHER_ID_START: Table = &[
    (0x1885, 0x1886),
    (0x2118, 0x2118),
    (0x212E, 0x212E),
    (0x309B, 0x309C),
];

/// Alphabetic or numeric characters that are in no identifier.
pub(crate) const NOT_IDENTIFIER: Table = &[
    (0x00B2, 0x00B3),
    (0x00B9, 0x00B9),
    (0x00BC, 0x00BE),
    (0x2070, 0x2070),
    (0x2074, 0x2079),
    (0x2080, 0x2089),
    (0x2150, 0x215F),
    (0x2189, 0x2189),
    // Enclosed alphanumerics: circled and parenthesized numbers and letters.
    (0x2460, 0x24FF),
    (0x2776, 0x2793),
    (0x2CFD, 0x2CFD),
    (0x2E2F, 0x2E2F),
    (0x3192, 0x3195),
    (0x3220, 0x3229),
    (0x3248, 0x324F),
    (0x3251, 0x325F),
    (0x3280, 0x3289),
    (0x32B1, 0x32BF),
    (0x1F100, 0x1F10C),
    (0x1F130, 0x1F149),
    (0x1F150, 0x1F169),
    (0x1F170, 0x1F189),
];

/// ID_Continue past the letters and digits: Other_ID_Continue, ZWNJ and ZWJ,
/// connector punctuation (Pc) and the combining marks (Mn, Mc) of the common
/// blocks, with each Indic script's nukta and virama.
pub(crate) const CONTINUE: Table = &[
    (0x00B7, 0x00B7),
    (0x0300, 0x036F),
    (0x0387, 0x0387),
    (0x0483, 0x0487),
    (0x0591, 0x05BD),
    (0x05BF, 0x05BF),
    (0x05C1, 0x05C2),
    (0x05C4, 0x05C5),
    (0x05C7, 0x05C7),
    (0x0610, 0x061A),
    (0x064B, 0x065F),
    (0x0670, 0x0670),
    (0x06D6, 0x06DC),
    (0x06DF, 0x06E4),
    (0x06E7, 0x06E8),
    (0x06EA, 0x06ED),
    (0x0711, 0x0711),
    (0x0730, 0x074A),
    (0x0900, 0x0903),
    (0x093A, 0x094F),
    (0x0951, 0x0957),
    (0x0962, 0x0963),
    (0x09BC, 0x09BC),
    (0x09CD, 0x09CD),
    (0x0A3C, 0x0A3C),
    (0x0A4D, 0x0A4D),
    (0x0ABC, 0x0ABC),
    (0x0ACD, 0x0ACD),
    (0x0B3C, 0x0B3C),
    (0x0B4D, 0x0B4D),
    (0x0BCD, 0x0BCD),
    (0x0C3C, 0x0C3C),
    (0x0C4D, 0x0C4D),
    (0x0CBC, 0x0CBC),
    (0x0CCD, 0x0CCD),
    (0x0D3B, 0x0D3C),
    (0x0D4D, 0x0D4D),
    (0x0DCA, 0x0DCA),
    (0x0E31, 0x0E31),
    (0x0E34, 0x0E3A),
    (0x0E47, 0x0E4E),
    (0x0EB1, 0x0EB1),
    (0x0EB4, 0x0EBC),
    (0x0EC8, 0x0ECE),
    (0x1369, 0x1371),
    (0x19DA, 0x19DA),
    (0x1AB0, 0x1ABD),
    (0x1ABF, 0x1ACE),
    (0x1DC0, 0x1DFF),
    (0x200C, 0x200D),
    (0x203F, 0x2040),
    (0x2054, 0x2054),
    (0x20D0, 0x20DC),
    (0x20E1, 0x20E1),
    (0x20E5, 0x20F0),
    (0x302A, 0x302F),
    (0x3099, 0x309A),
    (0x30FB, 0x30FB),
    (0xFE00, 0xFE0F),
    (0xFE20, 0xFE2F),
    (0xFE33, 0xFE34),
    (0xFE4D, 0xFE4F),
    (0xFF3F, 0xFF3F),
    (0xFF65, 0xFF65),
    (0x1D165, 0x1D169),
    (0x1D16D, 0x1D172),
    (0x1D17B, 0x1D182),
    (0x1D185, 0x1D18B),
    (0x1D1AA, 0x1D1AD),
    (0xE0100, 0xE01EF),
];

/// Whether `c` may start an identifier.
pub(crate) fn is_start(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_alphabetic() || c == '$' || c == '_';
    }
    has(OTHER_ID_START, c) || (c.is_alphabetic() && !has(NOT_IDENTIFIER, c))
}

/// Whether `c` may continue an identifier.
pub(crate) fn is_part(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_alphanumeric() || c == '$' || c == '_';
    }
    if has(NOT_IDENTIFIER, c) {
        return false;
    }
    is_start(c) || c.is_numeric() || has(CONTINUE, c)
}
