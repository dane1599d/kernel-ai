//! kaibookmarks: bookmarks and history for the browser app.
//!
//! Bookmarks come in and go out as the Netscape bookmark file, the HTML that
//! Firefox, Chrome, Edge and Safari all export. [`import`] reads it with a
//! tolerant tokenizer that knows only `DL`, `DT`, `H3`, `A` (and `H1` for
//! the root's name). Every other tag is skipped, and its text with it, unless
//! that text sits inside a title. [`export`] writes the same form, and
//! importing an export gives the same tree back.
//!
//! - **URLs** are opaque strings. Only `http:` and `https:` are kept.
//!   `javascript:`, `data:`, `file:` and every other scheme are dropped and
//!   counted in the [`Report`], so a bookmark file can't plant a script or a
//!   local path. Tabs and line breaks inside a URL are dropped first, as a URL
//!   parser drops them, so `java\nscript:` is still `javascript:`.
//! - **Titles** are plain text: references decoded, tags inside dropped,
//!   controls and every character textsafe says draws nothing (zero-width
//!   characters, bidi controls, tag characters ...) dropped, white space
//!   (U+2028 and U+2029 among it) collapsed to one space, and length capped.
//! - **Limits:** nesting deeper than [`Limits::max_depth`] is flattened into
//!   the deepest folder allowed, and items past [`Limits::max_items`] are
//!   dropped, both counted. No attribute is copied unless it is read, and
//!   every buffer stops at its cap, so a 1 MB attribute costs nothing.
//! - Duplicate URLs are kept: the same page in two folders is two bookmarks.
//!
//! [`History`] keeps visits per URL with a recency score, and deletes by
//! time range or by site.

#![no_std]

extern crate alloc;

mod export;
mod history;
mod import;
mod text;

pub use export::export;
pub use history::{Entry, History, HistoryLimits, MAX_TIME};
pub use import::{MAX_DEPTH, import};
pub use text::{Refused, clean_title, clean_url};

use alloc::string::String;
use alloc::vec::Vec;

/// A folder: the root, or an `H3` and the `DL` after it.
///
/// Its derived `Drop`, `Clone` and `PartialEq` recurse, one frame per level:
/// [`import`] never makes a tree deeper than [`MAX_DEPTH`], and a caller that
/// builds one by hand should stay within it too.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Folder {
    pub title: String,
    /// `ADD_DATE`, in seconds since 1970.
    pub add_date: Option<u64>,
    /// `LAST_MODIFIED`, in seconds since 1970.
    pub last_modified: Option<u64>,
    /// `PERSONAL_TOOLBAR_FOLDER="true"`: the bookmarks bar.
    pub toolbar: bool,
    pub children: Vec<Item>,
}

/// A bookmark: an `A` with an http or https `HREF`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Link {
    pub title: String,
    pub url: String,
    /// `ADD_DATE`, in seconds since 1970.
    pub add_date: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Folder(Folder),
    Link(Link),
}

/// The ceilings of an import.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The bytes of the file. A longer one is refused whole.
    pub max_input: usize,
    /// Folders inside folders. Deeper folders are kept as empty folders, and
    /// what they held goes into the folder at this depth. Held to
    /// [`MAX_DEPTH`].
    pub max_depth: usize,
    /// Folders and links together.
    pub max_items: usize,
    /// The characters of a title.
    pub max_title: usize,
    /// The bytes of a URL. A longer one is dropped.
    pub max_url: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_input: 64 << 20,
            max_depth: 64,
            max_items: 100_000,
            max_title: 1024,
            max_url: 8 << 10,
        }
    }
}

/// What an import dropped, and why.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Links kept.
    pub links: usize,
    /// Folders kept.
    pub folders: usize,
    pub javascript: usize,
    pub data: usize,
    pub file: usize,
    /// Links with another scheme.
    pub scheme: usize,
    /// Links with no `HREF`, no scheme, a control character, or a URL past
    /// [`Limits::max_url`].
    pub invalid: usize,
    /// Folders past [`Limits::max_depth`], kept empty, with their contents
    /// moved up.
    pub too_deep: usize,
    /// Items past [`Limits::max_items`], dropped.
    pub over_cap: usize,
    /// Tags cut off by the end of the file (a `>` that never came, often
    /// after an unclosed quote), which mean nothing.
    pub cut_off: usize,
}

/// Why an import was refused whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Longer than [`Limits::max_input`].
    TooLarge,
}
