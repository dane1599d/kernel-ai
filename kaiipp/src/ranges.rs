//! The print dialog's page ranges, copies and collation as IPP attributes.
//!
//! `"1-3, 5, 8-"` is read against the document's page count: each part is a
//! page (`5`), a range (`1-3`) or a range open at the end (`8-`, to the last
//! page), separated by commas with spaces allowed anywhere around a number
//! and one trailing comma. The result is sorted, overlapping and touching
//! ranges merged (`1-3, 4, 2` is `1-4`), an open end closed at the last page,
//! and is an IPP `page-ranges`, a `1setOf rangeOfInteger` (RFC 8011 5.2.7).
//!
//! What is refused, not repaired: no pages at all (a page count of 0), an
//! empty text, page 0, a range that runs backwards (`5-3`), a page past the
//! count (`3-` of 2 pages, `1-9` of 5), anything that is not an ASCII digit
//! (`-5`, `1--2`, `٣`, `1e3`), a number over `u32`, an empty part (`1,,2`),
//! more than [`MAX_RANGES`] parts (counted as written, before merging) and
//! text over [`MAX_TEXT`] bytes (refused unread). Nothing panics.
//!
//! Copies are 1 to [`MAX_COPIES`], and collation is the IPP
//! `multiple-document-handling` keyword, sent only when there is more than
//! one copy to collate.

use crate::{Attribute, Value};
use alloc::string::String;
use alloc::vec::Vec;

/// The most parts in the text, as written.
pub const MAX_RANGES: usize = 100;
/// The longest text read, in bytes.
pub const MAX_TEXT: usize = 1024;
/// The most copies.
pub const MAX_COPIES: u32 = 999;

/// Why a text or a number was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RangeError {
    /// A document with no pages (or more than `i32::MAX`, past what IPP
    /// carries).
    NoPages,
    /// Nothing in the text.
    Empty,
    /// More than [`MAX_TEXT`] bytes.
    TooLong,
    /// More than [`MAX_RANGES`] parts.
    TooMany,
    /// A part that is empty (`1,,2`).
    EmptyPart,
    /// Not a number: a sign, a letter, a non-ASCII digit, a missing start.
    BadNumber,
    /// A number over `u32`.
    TooBig,
    /// Page 0; pages count from 1.
    PageZero,
    /// A range that ends before it starts.
    Reversed,
    /// A page past the last.
    PastEnd,
    /// Copies of 0 or over [`MAX_COPIES`].
    BadCopies,
}

impl core::fmt::Display for RangeError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            RangeError::NoPages => "the document has no pages",
            RangeError::Empty => "no pages given",
            RangeError::TooLong => "the page range text is too long",
            RangeError::TooMany => "too many page ranges",
            RangeError::EmptyPart => "an empty part between commas",
            RangeError::BadNumber => "not a page number",
            RangeError::TooBig => "a page number that is too big",
            RangeError::PageZero => "pages start at 1",
            RangeError::Reversed => "a range that ends before it starts",
            RangeError::PastEnd => "a page past the end of the document",
            RangeError::BadCopies => "copies are 1 to 999",
        })
    }
}

/// Sorted, non-overlapping, non-touching page ranges, first page 1, each end
/// within the document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageRanges {
    ranges: Vec<(u32, u32)>,
    pages: u32,
}

fn number(s: &str) -> Result<u32, RangeError> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(RangeError::BadNumber);
    }
    // Leading zeros are not a size: only the digits that count are read.
    let s = s.trim_start_matches('0');
    if s.len() > 10 {
        return Err(RangeError::TooBig);
    }
    s.bytes()
        .try_fold(0u32, |a, b| {
            a.checked_mul(10)?.checked_add(u32::from(b - b'0'))
        })
        .ok_or(RangeError::TooBig)
}

fn trim(s: &str) -> &str {
    s.trim_matches([' ', '\t'])
}

impl PageRanges {
    /// Every page of a document of `pages` pages.
    pub fn all(pages: u32) -> Result<PageRanges, RangeError> {
        let pages = Self::check_pages(pages)?;
        Ok(PageRanges {
            ranges: alloc::vec![(1, pages)],
            pages,
        })
    }

    fn check_pages(pages: u32) -> Result<u32, RangeError> {
        if pages == 0 || pages > i32::MAX as u32 {
            Err(RangeError::NoPages)
        } else {
            Ok(pages)
        }
    }

    /// Reads `text` against a document of `pages` pages.
    pub fn parse(text: &str, pages: u32) -> Result<PageRanges, RangeError> {
        let pages = Self::check_pages(pages)?;
        if text.len() > MAX_TEXT {
            return Err(RangeError::TooLong);
        }
        let text = trim(text);
        if text.is_empty() {
            return Err(RangeError::Empty);
        }
        // One trailing comma is allowed.
        let body = text.strip_suffix(',').map_or(text, trim);
        if body.is_empty() {
            return Err(RangeError::EmptyPart);
        }
        let mut found: Vec<(u32, u32)> = Vec::new();
        for part in body.split(',') {
            if found.len() >= MAX_RANGES {
                return Err(RangeError::TooMany);
            }
            let part = trim(part);
            if part.is_empty() {
                return Err(RangeError::EmptyPart);
            }
            let (from, to) = match part.split_once('-') {
                None => {
                    let n = number(part)?;
                    (n, n)
                }
                Some((a, b)) => {
                    let from = number(trim(a))?;
                    let b = trim(b);
                    let to = if b.is_empty() { pages } else { number(b)? };
                    (from, to)
                }
            };
            if from == 0 || to == 0 {
                return Err(RangeError::PageZero);
            }
            if from > pages {
                return Err(RangeError::PastEnd);
            }
            if to < from {
                return Err(RangeError::Reversed);
            }
            if to > pages {
                return Err(RangeError::PastEnd);
            }
            found.push((from, to));
        }
        found.sort_unstable();
        let mut ranges: Vec<(u32, u32)> = Vec::with_capacity(found.len());
        for (from, to) in found {
            match ranges.last_mut() {
                // Touching (4 after 3) merges as well as overlapping.
                Some(last) if from <= last.1.saturating_add(1) => last.1 = last.1.max(to),
                _ => ranges.push((from, to)),
            }
        }
        Ok(PageRanges { ranges, pages })
    }

    /// The ranges, ascending.
    pub fn ranges(&self) -> &[(u32, u32)] {
        &self.ranges
    }

    /// The pages in the document.
    pub const fn document_pages(&self) -> u32 {
        self.pages
    }

    /// How many pages the ranges hold.
    pub fn page_total(&self) -> u32 {
        self.ranges.iter().map(|&(a, b)| b - a + 1).sum()
    }

    pub fn contains(&self, page: u32) -> bool {
        self.ranges.iter().any(|&(a, b)| (a..=b).contains(&page))
    }

    /// Whether every page is selected.
    pub fn is_all(&self) -> bool {
        self.ranges == [(1, self.pages)]
    }

    /// As written back: `1-3,5,8-10` (a one-page range is just the page).
    pub fn text(&self) -> String {
        use core::fmt::Write;
        let mut s = String::new();
        for (i, &(a, b)) in self.ranges.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            let _ = if a == b {
                write!(s, "{a}")
            } else {
                write!(s, "{a}-{b}")
            };
        }
        s
    }

    /// The IPP `page-ranges` attribute: a 1setOf rangeOfInteger.
    pub fn attribute(&self) -> Attribute {
        Attribute::many(
            "page-ranges",
            self.ranges
                .iter()
                .map(|&(a, b)| Value::Range(a as i32, b as i32))
                .collect(),
        )
    }
}

/// Copies, 1 to [`MAX_COPIES`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Copies(u32);

impl Copies {
    pub const ONE: Copies = Copies(1);

    pub const fn new(n: u32) -> Result<Copies, RangeError> {
        if n == 0 || n > MAX_COPIES {
            Err(RangeError::BadCopies)
        } else {
            Ok(Copies(n))
        }
    }

    /// From what was typed: ASCII digits, spaces around, 1 to 999.
    pub fn parse(text: &str) -> Result<Copies, RangeError> {
        number(trim(text))
            .map_err(|_| RangeError::BadCopies)
            .and_then(Copies::new)
    }

    pub const fn get(self) -> u32 {
        self.0
    }
}

/// The page selection, copies and collation of one print job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrintRange {
    /// None prints every page.
    pub pages: Option<PageRanges>,
    pub copies: Copies,
    /// Whole copies one after another (1 2 3, 1 2 3) rather than page by
    /// page (1 1, 2 2, 3 3).
    pub collate: bool,
}

impl Default for PrintRange {
    fn default() -> Self {
        PrintRange {
            pages: None,
            copies: Copies::ONE,
            collate: true,
        }
    }
}

impl PrintRange {
    /// The Job Template attributes to put in the job group: `page-ranges`
    /// unless every page is selected, `copies` unless 1, and
    /// `multiple-document-handling` (`separate-documents-collated-copies` or
    /// `-uncollated-copies`) only when there are several copies to collate.
    pub fn attributes(&self) -> Vec<Attribute> {
        let mut v = Vec::new();
        if let Some(p) = self.pages.as_ref().filter(|p| !p.is_all()) {
            v.push(p.attribute());
        }
        if self.copies.get() > 1 {
            v.push(Attribute::one(
                "copies",
                Value::Integer(self.copies.get() as i32),
            ));
            let how = if self.collate {
                "separate-documents-collated-copies"
            } else {
                "separate-documents-uncollated-copies"
            };
            v.push(Attribute::one(
                "multiple-document-handling",
                Value::Keyword(how.into()),
            ));
        }
        v
    }
}
