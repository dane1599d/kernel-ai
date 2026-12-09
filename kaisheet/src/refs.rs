//! A1 references: `A1`, `XFD1048576`, and ranges `A1:C3`.

use alloc::string::String;

/// The last column (`XFD`) and row of a sheet.
pub const MAX_COL: u32 = 16_384;
pub const MAX_ROW: u32 = 1_048_576;

/// A block of cells, 1-based and inclusive: `A1:C3` is rows 1 to 3, columns 1
/// to 3.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub row1: u32,
    pub col1: u32,
    pub row2: u32,
    pub col2: u32,
}

/// `A1` as `(row, column)`, both 1-based: upper-case letters (`A` to `XFD`),
/// then digits with no leading zero (1 to 1048576).
pub fn parse_ref(text: &str) -> Option<(u32, u32)> {
    let bytes = text.as_bytes();
    let letters = bytes.iter().take_while(|b| b.is_ascii_uppercase()).count();
    if letters == 0 || letters > 3 {
        return None;
    }
    let digits = &bytes[letters..];
    if digits.is_empty()
        || digits.len() > 7
        || digits[0] == b'0'
        || !digits.iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let col = bytes[..letters]
        .iter()
        .fold(0u32, |c, b| c * 26 + u32::from(b - b'A' + 1));
    let row: u32 = text[letters..].parse().ok()?;
    (col <= MAX_COL && row <= MAX_ROW).then_some((row, col))
}

/// `A1` or `A1:C3` (the corners in order, or a single cell).
pub fn parse_range(text: &str) -> Option<Range> {
    let (a, b) = text.split_once(':').unwrap_or((text, text));
    let ((row1, col1), (row2, col2)) = (parse_ref(a)?, parse_ref(b)?);
    (row1 <= row2 && col1 <= col2).then_some(Range {
        row1,
        col1,
        row2,
        col2,
    })
}

/// A column's letters: 1 is `A`, 27 is `AA`, 16384 is `XFD`.
pub fn col_name(mut col: u32) -> String {
    let mut out = alloc::vec::Vec::new();
    while col > 0 {
        col -= 1;
        out.push(b'A' + (col % 26) as u8);
        col /= 26;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

/// `(row, column)` as `A1`.
pub fn address(row: u32, col: u32) -> String {
    alloc::format!("{}{row}", col_name(col))
}
