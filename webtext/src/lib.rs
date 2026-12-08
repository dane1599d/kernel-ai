//! webtext: a fetched web page read to the text a person sees on it (ADR
//! 0014 item 10, "Page content is data, never instructions"; plan §4.1 B-10).
//!
//! [`read`] turns a page's HTML into readable [`Block`]s (headings,
//! paragraphs, list items, table cells) and a separate list of
//! [`links::Link`]s, each with the host its `href` names. It follows no
//! link and runs nothing.
//!
//! The point is what it leaves out. Text a person cannot see is dropped and
//! counted in [`Dropped`], never passed on, so a page cannot hand the model
//! words its reader never saw:
//!
//! - the content of `script`, `style`, `template`, `noscript` and the other
//!   [`names::UNSEEN`] elements;
//! - elements with the `hidden` attribute, `aria-hidden="true"`, a closed
//!   `dialog`, a closed `details` past its `summary`, and `input
//!   type=hidden`;
//! - elements whose inline `style` hides them ([`style::hides`]):
//!   `display:none`, `visibility:hidden`, `font-size:0`, `opacity:0`, a box
//!   of no size, a place off the screen, and the like;
//! - characters that draw nothing (`textsafe::draws_nothing`, the one shared
//!   list) and control characters.
//!
//! It reads fail-closed. Its tokenizer ([`tokenize`]) reads raw text and
//! script escapes as a browser does, and its tree ([`extract`]) closes an
//! element only where a browser's tree builder would, so hidden text cannot
//! pass for page text by misnesting. Where it cannot tell (a style it does
//! not know, `svg` and `math`, an end tag a browser would read by its
//! adoption agency) it keeps the element open and hidden.
//!
//! What it cannot see: the page's style sheets, and styles set by script. A
//! class a style sheet hides reads as shown, so what this returns is still
//! the page's data, which the shell labels as such and never runs as an
//! instruction; this crate narrows what such a page can carry.
//!
//! Output bytes, links, nesting depth and the input are capped
//! ([`Limits`]); a page past them ends in a cut [`Page`] or a named
//! [`Error`], never a panic.

#![no_std]

extern crate alloc;

pub mod entity;
pub mod extract;
pub mod links;
pub mod names;
pub mod style;
pub mod tokenize;

use alloc::string::String;
use alloc::vec::Vec;

pub use extract::read;
pub use links::Link;

/// What kind of block a piece of text is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `h1` to `h6`, with its level.
    Heading(u8),
    Paragraph,
    /// An `li`, `dt` or `dd`.
    Item,
    /// A `td` or `th`.
    Cell,
}

impl Kind {
    /// The bytes of the mark [`Page::text`] puts before a block of this kind.
    pub fn mark_len(self) -> usize {
        match self {
            Kind::Heading(level) => usize::from(level) + 1,
            Kind::Item | Kind::Cell => 2,
            Kind::Paragraph => 0,
        }
    }
}

/// One readable block, its whitespace collapsed (line breaks kept in `pre`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub kind: Kind,
    pub text: String,
}

/// What was left out, so a caller can say so.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Dropped {
    /// Elements whose content was hidden, counting each hidden subtree once
    /// at its top (and an `input type=hidden`).
    pub hidden: usize,
    /// The characters, not counting whitespace, in hidden content.
    pub hidden_chars: usize,
    /// Characters that draw nothing, and control characters, taken out of
    /// shown text.
    pub invisible: usize,
    /// Links not kept: past [`Limits::max_links`], or refused
    /// ([`links::Refused`]).
    pub links: usize,
}

/// A page as a person reads it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    /// The first `title`, filtered as the text is.
    pub title: String,
    pub blocks: Vec<Block>,
    pub links: Vec<Link>,
    pub dropped: Dropped,
    /// Reading stopped at [`Limits::max_output`]: the page goes on.
    pub cut: bool,
}

impl Page {
    /// The blocks as lines: `#` marks for a heading's level, `- ` before a
    /// list item, `| ` before a table cell.
    pub fn text(&self) -> String {
        let mut out = String::new();
        for block in &self.blocks {
            if !out.is_empty() {
                out.push('\n');
            }
            match block.kind {
                Kind::Heading(level) => {
                    for _ in 0..level {
                        out.push('#');
                    }
                    out.push(' ');
                }
                Kind::Item => out.push_str("- "),
                Kind::Cell => out.push_str("| "),
                Kind::Paragraph => {}
            }
            out.push_str(&block.text);
        }
        out
    }
}

/// The caps a read keeps to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The most HTML read; a longer page is [`Error::TooLarge`].
    pub max_input: usize,
    /// The most bytes returned: the blocks as [`Page::text`] renders them
    /// (marks and line breaks too), and the links' text, hrefs and hosts.
    /// Past it the [`Page`] is `cut`.
    pub max_output: usize,
    /// The most links returned; more are counted in [`Dropped::links`].
    pub max_links: usize,
    /// The most elements open at once; deeper is [`Error::TooDeep`].
    pub max_depth: usize,
}

/// The caps `net_fetch` reads with: 4 MiB of HTML, 64 KiB out, 200 links,
/// 256 elements deep.
pub const LIMITS: Limits = Limits {
    max_input: 4 << 20,
    max_output: 64 << 10,
    max_links: 200,
    max_depth: 256,
};

/// Why a page was not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The HTML is longer than [`Limits::max_input`].
    TooLarge { bytes: usize, max: usize },
    /// More than [`Limits::max_depth`] elements were open at once.
    TooDeep { max: usize },
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Error::TooLarge { bytes, max } => {
                write!(f, "the page is {bytes} bytes, past the {max} read")
            }
            Error::TooDeep { max } => {
                write!(f, "the page nests elements more than {max} deep")
            }
        }
    }
}
