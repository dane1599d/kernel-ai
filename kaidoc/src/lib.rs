//! kaidoc, `.docx` and `.odt` reading (P6 plan W-4, the host half): the XML
//! parts of a document into one text model, [`Doc`]: paragraphs, headings
//! (levels 1 to 10), bold and italic runs, list items (level, bullet or
//! numbered) and tables. It reads and never edits.
//!
//! The caller opens the zip and hands over the parts it asks for through
//! [`Parts`] (so this crate has no zip, and no `std`): [`read_docx`] wants
//! `word/document.xml` and reads `word/numbering.xml` and `word/styles.xml`
//! when they are there; [`read_odt`] wants `content.xml` and reads
//! `styles.xml` and `mimetype` when they are there.
//!
//! The XML reader ([`xml`]) is this crate's own. A file with a `<!DOCTYPE`,
//! and so any entity declaration, is [`Error::Doctype`]: only the five built-in
//! entities and character references are ever expanded, so nothing grows.
//! A part longer than [`Limits::max_part`], nesting past
//! [`Limits::max_depth`] (and tables nested past 32), more than
//! [`Limits::max_paragraphs`] paragraphs, [`Limits::max_cells`] tables, rows
//! and cells, or [`Limits::max_text`] bytes of text is [`Error::TooBig`]. An attribute value longer than `max_value` is read as
//! absent and a style name longer than 256 bytes as no name, so a long path or
//! alt text in a part that is skipped costs nothing and fails nothing.
//! A cut or mismatched tag, a missing main part, a character XML does not
//! allow and bad UTF-8 are named errors too; no input panics.
//!
//! A heading in a numbered style is both: its `heading` level and an `item`
//! with its list level and kind.
//!
//! Not read: headers, footers, footnotes, comments, text boxes, tracked
//! deletions, images and fields' instructions; merged cells (a covered ODF
//! cell is dropped, a docx merge shows as the cells there are); a style's
//! `basedOn` in a docx (a heading is found by its own style name or an
//! outline level) and its `numStyleLink`; repeat counts such as
//! `table:number-columns-repeated`.
//!
//! `no_std` with `alloc`.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod build;
mod docx;
mod odt;
pub mod xml;

use alloc::string::String;
use alloc::vec::Vec;

/// What a document may cost to read.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Bytes in any one part.
    pub max_part: usize,
    /// Elements open at once.
    pub max_depth: usize,
    /// Paragraphs and headings, in tables too.
    pub max_paragraphs: usize,
    /// Tables, rows and cells together.
    pub max_cells: usize,
    /// Bytes of text, all runs together.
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
            max_paragraphs: 200_000,
            max_cells: 200_000,
            max_text: 32 << 20,
            max_attrs: 64,
            max_value: 4096,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// A part the format needs is not there (the name).
    Missing(&'static str),
    /// A ceiling in [`Limits`] (which) was passed.
    TooBig(&'static str),
    BadUtf8,
    /// A `<!DOCTYPE`, so possibly entity declarations: refused.
    Doctype,
    /// An entity other than the five built in, or a bad character reference.
    BadEntity,
    /// The part ends inside a tag, a comment or an open element.
    Truncated,
    /// An end tag that does not close the element open.
    Mismatched,
    /// Anything else not well formed, or not what the format has (what).
    Malformed(&'static str),
    /// A kind of file this crate does not read (which).
    Unsupported(&'static str),
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Error::Missing(part) => write!(f, "the document has no {part}"),
            Error::TooBig(what) => write!(f, "too many or too large: {what}"),
            Error::BadUtf8 => f.write_str("the XML is not UTF-8"),
            Error::Doctype => f.write_str("the XML declares entities (a DOCTYPE)"),
            Error::BadEntity => f.write_str("an unknown entity or bad character reference"),
            Error::Truncated => f.write_str("the XML ends too soon"),
            Error::Mismatched => f.write_str("an end tag does not match its start tag"),
            Error::Malformed(what) => write!(f, "malformed: {what}"),
            Error::Unsupported(what) => write!(f, "not read: {what}"),
        }
    }
}

/// The parts of a document's zip, by name (`word/document.xml`).
pub trait Parts {
    fn part(&self, name: &str) -> Option<&[u8]>;
}

impl Parts for [(&str, &[u8])] {
    fn part(&self, name: &str) -> Option<&[u8]> {
        self.iter().find(|(n, _)| *n == name).map(|(_, b)| *b)
    }
}

impl<const N: usize> Parts for [(&str, &[u8]); N] {
    fn part(&self, name: &str) -> Option<&[u8]> {
        self.as_slice().part(name)
    }
}

/// A document: its blocks in order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Doc {
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Para(Para),
    Table(Table),
}

/// A paragraph, which is a heading if `heading` is set and a list item if
/// `item` is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Para {
    /// 1 to 10.
    pub heading: Option<u8>,
    pub item: Option<Item>,
    /// Text in the order read; neighbours differ in their marks.
    pub runs: Vec<Run>,
}

/// A paragraph's place in a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Item {
    /// 0 for the outermost list.
    pub level: u8,
    /// Numbered rather than bulleted.
    pub ordered: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Table {
    pub rows: Vec<Vec<Cell>>,
}

/// A cell holds blocks: paragraphs, and tables inside the cell.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    pub blocks: Vec<Block>,
}

impl Para {
    /// The paragraph's text, marks dropped.
    pub fn text(&self) -> String {
        self.runs.iter().map(|r| r.text.as_str()).collect()
    }
}

impl Doc {
    /// Plain text: a paragraph to a line, a table's cells split by tabs and
    /// its rows by lines.
    pub fn text(&self) -> String {
        let mut out = String::new();
        plain(&self.blocks, &mut out);
        out
    }
}

fn plain(blocks: &[Block], out: &mut String) {
    for block in blocks {
        match block {
            Block::Para(p) => {
                out.push_str(&p.text());
                out.push('\n');
            }
            Block::Table(t) => {
                for row in &t.rows {
                    for (i, cell) in row.iter().enumerate() {
                        if i > 0 {
                            out.push('\t');
                        }
                        let at = out.len();
                        plain(&cell.blocks, out);
                        // A cell's own line ends fold into its row's.
                        while out.len() > at && out.ends_with('\n') {
                            out.pop();
                        }
                    }
                    out.push('\n');
                }
            }
        }
    }
}

/// A `.docx`: `word/document.xml`, with `word/numbering.xml` (bullet or
/// numbered) and `word/styles.xml` (heading names) when present.
pub fn read_docx<P: Parts + ?Sized>(parts: &P, limits: &Limits) -> Result<Doc, Error> {
    docx::read(parts, limits)
}

/// An `.odt`: `content.xml`, with `styles.xml` when present. A `mimetype` part
/// that is there must say a text document.
pub fn read_odt<P: Parts + ?Sized>(parts: &P, limits: &Limits) -> Result<Doc, Error> {
    odt::read(parts, limits)
}
