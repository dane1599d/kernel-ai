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
//! - the content of `script`, `style`, `template`, `noscript`, `svg`,
//!   `math` and the other [`names::UNSEEN`] elements;
//! - elements with the `hidden` attribute, `aria-hidden="true"`, `popover`,
//!   a closed `dialog`, a closed `details` past its first `summary`, the
//!   light DOM of a declarative shadow host, the options of a one-line
//!   `select` (which draws one, chosen as it closes), labelled options, and
//!   `input type=hidden`;
//! - elements whose inline `style` hides them ([`style`]): `display:none`,
//!   `visibility:hidden`, a box of no size, a place off the screen, and the
//!   like; and text whose opacity or font size, compounded down the tree,
//!   is too small, or whose colour is near its background's (inline styles,
//!   `<font color>`, `<body text link vlink>`, and `bgcolor` on the body,
//!   tables and their parts, and `marquee`);
//! - characters that draw nothing (`textsafe::draws_nothing`, the one shared
//!   list) and control characters.
//!
//! It reads fail-closed. Its tokenizer ([`tokenize`]) reads raw text and
//! script escapes as a browser does, and its tree ([`extract`]) closes an
//! element only where a browser's tree builder would, foreign content
//! (`svg`, `math`) included, so hidden text cannot pass for page text by
//! misnesting. Where it cannot tell (an end tag a browser would read by its
//! adoption agency, a reference it does not know in an attribute) it keeps
//! the element open and hidden, or refuses the value.
//!
//! What it cannot see: the page's style sheets, and styles set by script. A
//! class a style sheet hides reads as shown, so what this returns is still
//! the page's data, which the shell labels as such and never runs as an
//! instruction; this crate narrows what such a page can carry, and says
//! when the page has style sheets or drawing it does not check
//! ([`Page::unverified`]).
//!
//! Output bytes, links, nesting depth, the input and the work a read does
//! are capped ([`Limits`]); a page past them ends in a cut [`Page`] or a
//! named [`Error`], never a panic.

#![no_std]

extern crate alloc;

pub mod color;
pub mod doctype;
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

/// What was left out, so a caller can say so. Once a page is cut, what
/// follows is not counted: the counts are then of the part read.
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
    /// Links refused ([`links::Refused`]).
    pub links_refused: usize,
    /// Links past [`Limits::max_links`].
    pub links_over: usize,
}

/// A page as a person reads it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    /// The document's title, its first `title` (hidden or not), filtered as
    /// the text is.
    pub title: String,
    /// The title was longer than is kept.
    pub title_cut: bool,
    pub blocks: Vec<Block>,
    pub links: Vec<Link>,
    pub dropped: Dropped,
    /// Reading stopped at [`Limits::max_output`]: the page goes on.
    pub cut: bool,
    /// The page draws in ways this does not check, so its text may hold
    /// what a person does not see. Set by:
    ///
    /// - a style sheet: `<link rel=stylesheet>`, or any non-empty `<style>`,
    ///   in HTML or `svg` (`@import` and rules split across chunks too);
    /// - a colour not read whole: an unparsed `color`, `background-color`
    ///   or colour in `background`, a translucent one, or a
    ///   `-webkit-text-fill-color`;
    /// - a look set on `html` or `body` after text was read or while
    ///   elements are open (colours, opacity, size, `link`/`vlink`);
    /// - drawing not modelled: a clipped box of set size, a `clip-path` that
    ///   does not hide all, any `filter` but `opacity()`, a blend mode, a
    ///   3D transform or a rotation about another axis, text drawn in
    ///   another order (`bdo`, a bidi override);
    /// - a `link` or `meta` with attributes past the cap, and a refresh to
    ///   another page within a second;
    /// - the tree-construction parse errors the HTML Standard names that
    ///   can change what is drawn, on top of what the reader does there: an
    ///   ignored start or end tag (a table part outside a table, a second
    ///   `form`, an end tag that finds nothing), an end tag that closes
    ///   past elements it should not (after the implied end tags), the
    ///   adoption agency on misnested formatting, foster parenting out of a
    ///   table (elements and text), a cell outside a row, ruby parts out of
    ///   place, a breakout from `svg` or `math`, a second `body` or `html`
    ///   or a `body` after the body began, a start tag in a select other
    ///   than its own, and nested `a`, `button`, `nobr` and headings. In a
    ///   template's content, which is no page's, only the body's own
    ///   start-tag errors go unflagged (a second `form`, `html`, `head`,
    ///   `image`, a nested `button` or `nobr`, a start tag in a select);
    ///   fostering, table shapes, the adoption agency and end-tag errors
    ///   there still flag. Left unflagged, as
    ///   the tree is the same: an `html` start tag after text (`x<html>`),
    ///   a `head` after the head's content (`<title>t</title><head>`), text
    ///   or tags after `</body>` or `</html>`, a void element fostered out
    ///   of a table, a doctype after the first tag or text, a self-closing
    ///   non-void tag, elements left open at the end, and a missing
    ///   doctype (quirks mode is modelled where it changes a table's look);
    /// - presentational drawing not read: a `background` image attribute
    ///   (body, tables, rows, cells, columns), a marquee's size over 1px,
    ///   a column's or column group's background, a `background` shorthand
    ///   with an image or more than one layer, and a `link`, `vlink` or
    ///   legacy colour cut, or holding a space only Chromium trims.
    pub unverified: bool,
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
    /// The most links returned; more are counted in [`Dropped::links_over`].
    pub max_links: usize,
    /// The most elements open at once; deeper is [`Error::TooDeep`]. Also the
    /// most formatting elements kept to reopen; more is [`Error::TooComplex`].
    pub max_depth: usize,
}

/// The caps for a whole page: 4 MiB of HTML, 64 KiB out, 200 links, 256
/// elements deep. `net_fetch` reads with these and no links.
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
    /// The page took more tree work than its size allows: 64 steps a byte,
    /// and a million more (misnesting that reopens elements over and over). Or
    /// it left more than [`Limits::max_depth`] formatting elements to reopen.
    TooComplex,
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
            Error::TooComplex => write!(f, "the page's markup takes too much work to read"),
        }
    }
}
