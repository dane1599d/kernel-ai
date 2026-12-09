//! kaisheet, read-only `.xlsx` (P6 plan W-4): a workbook's parts into sheets
//! of cells. It reads and never edits, and never evaluates a formula.
//!
//! The caller opens the zip and hands over the parts through [`Parts`]
//! (kaidoc's trait, so this crate has no zip and no `std`): [`read`] wants
//! `xl/workbook.xml` (sheet names and order, and the date base). When
//! `xl/_rels/workbook.xml.rels` is there it says which part is each sheet's,
//! and which are the shared strings and the styles (a workbook whose
//! relationships name neither has none, whatever else is in the file); a
//! target is a path from `xl/` (or `/` from the root) with `.` and `..`
//! resolved, refused only when it climbs out of the package, and only the
//! sheets', the strings' and the styles' targets are looked at. Without the
//! relationships part a sheet is `xl/worksheets/sheetN.xml` (N its place in
//! the list from 1), and the strings and styles are `xl/sharedStrings.xml`
//! and `xl/styles.xml` when given. Two sheets may not share a relationship or
//! a part, and a name is at most 31 characters, as in Excel. A sheet named but
//! not given is [`Error::MissingSheet`]; a chart sheet (its relationship is
//! not a worksheet) is left out. The XML reader is kaidoc's
//! ([`kaidoc::xml`]): any `<!DOCTYPE` is refused, so no entity is expanded,
//! and the subtree of an `mc:Fallback` is skipped in every part.
//!
//! - **Cells.** A [`Cell`] has its 1-based row and column, a [`Value`] and
//!   the text of its formula. A value is a number, text (a shared or inline
//!   string, or a formula's string result, with `_xHHHH_` escapes decoded:
//!   `_x000D_` is a carriage return, `_x005F_` an underscore), a boolean
//!   (`0` or `1`), an error (`#N/A`, `#DIV/0!` and the rest, as written), or
//!   a date: a number in a cell whose format shows a date or time, or an ISO
//!   8601 date a `t="d"` cell holds. A formula's cached value is its value;
//!   its text is kept in [`Cell::formula`] and never evaluated (a shared
//!   formula's followers have no text). A cell with neither value nor formula
//!   is left out of [`Sheet::cells`], though it counts against
//!   [`Limits::max_cells`]. Text is kept as written, white space and all
//!   (`xml:space` is not looked at).
//! - **Dates.** [`serial_to_datetime`] counts from 1900 (with Lotus's
//!   1900-02-29, serial 60, and serial 0 as 1900-01-00) or, when the workbook
//!   says `date1904`, from 1904-01-01; to the nearest second (a format's
//!   milliseconds are lost). A [`Value::Date`] says what its format shows
//!   ([`Shows`]); for a time alone the date part means nothing. A serial that
//!   is negative or past 9999-12-31 stays a [`Value::Number`], and so does a
//!   length of time (`[h]:mm`, `[m]`, `[s]`), which is not a point in time.
//!   A format is read by its first section: a `y`, `d`, `e`, `g`, `b` or an
//!   `m` that is a month is a date, an `h`, an `s`, AM/PM or an `m` after an
//!   `h` or before an `s` a time; `General`, quoted and escaped text and the
//!   `E+` of a scientific format are not. A letter of these left unquoted in
//!   a number format reads as one. A cell format that is not in the table is
//!   General and `applyNumberFormat` is not looked at, as in Excel.
//! - **A1.** A cell's `r` is `A` to `XFD`, then 1 to 1048576, upper case, no
//!   leading zeros ([`parse_ref`]); a cell with no `r` follows the one before,
//!   but one whose `r` (or a row's, or a cell's `s` or `t`, or a sheet's
//!   `r:id`, or a relationship's `Id`, `Type` or `Target`) is too long to
//!   read is refused, not taken as absent. Rows are strictly increasing and so
//!   are the cells in a row ([`Error::RowOrder`], [`Error::CellOrder`]), so
//!   [`Sheet::cells`] is in order and [`Sheet::get`] is a search. A cell's `r`
//!   must be in its row.
//! - **Merged ranges** are listed in [`Sheet::merged`] as written (a backwards
//!   one is refused); the cells they cover are as the file has them.
//! - **Ceilings.** [`Limits`]: a part's size, nesting, the sheets, the cells
//!   (every `<c>`, empty ones too, over all sheets), the shared strings, the
//!   custom number formats and the cell formats (looked up in a map, so a
//!   million of the one costs a million searches of thousands, not a
//!   product), the merges, and the bytes of text (shared strings, and each
//!   copy a cell makes of one, with inline strings and formulas). Past one is
//!   [`Error::TooBig`].
//! - **A bad value refuses the workbook.** A shared string's index past the
//!   table is [`Error::SharedIndex`]; a number (`inf`, `1e400`), boolean
//!   (`TRUE`), error, date or type that is not valid, or a reference that is
//!   not plain A1 (`$A$1`, `a1`), is [`Error::Cell`] or
//!   [`Error::Reference`], naming the cell: a file Excel would not open is
//!   not guessed at. No input panics.
//!
//! Not read: styles beyond which formats show dates, rich text's runs (a
//! string's text is read whole), phonetic text, comments, tables, charts,
//! defined names, hyperlinks.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod book;
mod date;
mod refs;
mod sheet;
mod text;

pub use date::{DateTime, Shows, serial_to_datetime};
pub use kaidoc::Parts;
pub use refs::{MAX_COL, MAX_ROW, Range, address, col_name, parse_range, parse_ref};

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

/// What a workbook may cost to read.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Bytes in any one part.
    pub max_part: usize,
    /// Elements open at once.
    pub max_depth: usize,
    pub max_sheets: usize,
    /// `<c>` elements over all sheets, empty ones too.
    pub max_cells: usize,
    /// Shared strings, and cell formats.
    pub max_strings: usize,
    /// Custom number formats (Excel allows a few hundred).
    pub max_formats: usize,
    /// Merged ranges over all sheets.
    pub max_merges: usize,
    /// Bytes of text held: shared strings, each copy a cell makes, inline
    /// strings and formulas.
    pub max_text: usize,
    /// Attributes on one element.
    pub max_attrs: usize,
    /// Bytes in one attribute's value; a longer one reads as absent.
    pub max_value: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_part: 32 << 20,
            max_depth: 100,
            max_sheets: 256,
            max_cells: 1_000_000,
            max_strings: 1_000_000,
            max_formats: 5000,
            max_merges: 100_000,
            max_text: 32 << 20,
            max_attrs: 64,
            max_value: 4096,
        }
    }
}

impl Limits {
    pub(crate) fn xml(&self) -> kaidoc::Limits {
        kaidoc::Limits {
            max_part: self.max_part,
            max_depth: self.max_depth,
            max_attrs: self.max_attrs,
            max_value: self.max_value,
            ..kaidoc::Limits::default()
        }
    }
}

/// Why a workbook was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The XML of a part: bad UTF-8, a DOCTYPE, a cut or mismatched tag,
    /// nesting past [`Limits::max_depth`], a part past [`Limits::max_part`].
    Xml(kaidoc::Error),
    /// `xl/workbook.xml` is not there.
    Missing(&'static str),
    /// A ceiling in [`Limits`] (which) was passed.
    TooBig(&'static str),
    /// Something wrong in the workbook's sheet list or relationships.
    Workbook(&'static str),
    /// A sheet named in the workbook whose part was not given.
    MissingSheet(String),
    /// A cell or range reference that is not A1 within `XFD1048576`.
    Reference { sheet: String, why: &'static str },
    /// A row that is not after the one before (out of order or repeated).
    RowOrder { sheet: String, row: u32 },
    /// A cell that is not after the one before it in its row.
    CellOrder { sheet: String, row: u32, col: u32 },
    /// A shared string index at or past the table's end.
    SharedIndex {
        sheet: String,
        row: u32,
        col: u32,
        index: u64,
    },
    /// A cell whose value or type is not valid.
    Cell {
        sheet: String,
        row: u32,
        col: u32,
        why: &'static str,
    },
}

impl From<kaidoc::Error> for Error {
    fn from(e: kaidoc::Error) -> Self {
        Error::Xml(e)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Xml(e) => write!(f, "{e}"),
            Error::Missing(part) => write!(f, "the workbook has no {part}"),
            Error::TooBig(what) => write!(f, "too many or too large: {what}"),
            Error::Workbook(why) => write!(f, "the sheet list is wrong: {why}"),
            Error::MissingSheet(name) => write!(f, "the sheet {name:?} is not in the file"),
            Error::Reference { sheet, why } => write!(f, "{sheet:?}: a reference is bad: {why}"),
            Error::RowOrder { sheet, row } => {
                write!(f, "{sheet:?}: row {row} is not after the row before")
            }
            Error::CellOrder { sheet, row, col } => write!(
                f,
                "{sheet:?}: {} is not after the cell before",
                address(*row, *col)
            ),
            Error::SharedIndex {
                sheet,
                row,
                col,
                index,
            } => write!(
                f,
                "{sheet:?}: {} names shared string {index}, which is not there",
                address(*row, *col)
            ),
            Error::Cell {
                sheet,
                row,
                col,
                why,
            } => write!(f, "{sheet:?}: {} is bad: {why}", address(*row, *col)),
        }
    }
}

/// A cell's value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// No value (a formula with no cached result).
    Empty,
    Number(f64),
    Text(String),
    Bool(bool),
    /// An error as written: `#DIV/0!`, `#N/A`, `#NAME?`.
    Error(String),
    /// A number in a date or time format, or an ISO date a cell holds
    /// (`t="d"`), and what its format shows: for a time alone
    /// ([`Shows::Time`]) the date part is only the day the serial counts to
    /// and means nothing. A length of time (`[h]:mm`) stays a [`Value::Number`].
    Date(DateTime, Shows),
}

/// One cell with something in it. Rows and columns are 1-based.
#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub row: u32,
    pub col: u32,
    pub value: Value,
    /// A formula's text, without the `=`; never evaluated.
    pub formula: Option<String>,
}

impl Cell {
    /// `A1` for row 1, column 1.
    pub fn address(&self) -> String {
        address(self.row, self.col)
    }
}

/// One sheet: its cells in row order, and its merged ranges.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sheet {
    pub name: String,
    /// Hidden, or very hidden.
    pub hidden: bool,
    pub cells: Vec<Cell>,
    pub merged: Vec<Range>,
}

impl Sheet {
    /// The cell at `row` and `col` (1-based), if it has something in it.
    pub fn get(&self, row: u32, col: u32) -> Option<&Cell> {
        self.cells
            .binary_search_by_key(&(row, col), |c| (c.row, c.col))
            .ok()
            .map(|i| &self.cells[i])
    }
}

/// A workbook: its sheets in order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Workbook {
    /// Dates count from 1904-01-01.
    pub date1904: bool,
    pub sheets: Vec<Sheet>,
}

/// Reads the workbook in `parts`.
pub fn read<P: Parts + ?Sized>(parts: &P, limits: &Limits) -> Result<Workbook, Error> {
    book::read(parts, limits)
}
