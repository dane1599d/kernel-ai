//! The caller's own `Dir` at query time (S3c; condition 5 of the S3 design):
//! what a query may rank, and each result checked again before it is sent.
//!
//! A caller sends its `Dir` with the query. The OS half (`user/src/bin/search`)
//! finds the folder under [`HOME`] that `Dir` is rooted at, from its object,
//! and the query is ranked over that folder alone ([`Rooted`], an [`Access`]).
//! Object ids are per volume, so finding the root is not proof on its own: each
//! hit is then opened through the caller's own `Dir`, and one it does not reach
//! as the same file is taken out of the reply ([`recheck`]).

use crate::Access;
use crate::text::Reply;
use alloc::string::String;
use semindex::scope::{HOME, clean, within};

/// Why a reply could not be checked: it was not one [`crate::text`] writes.
const NOT_A_REPLY: &str = "the reply could not be checked";

/// The folder a caller's `Dir` is rooted at: it may read that folder and what
/// is under it, nothing else.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rooted {
    root: String,
}

impl Rooted {
    /// `root`, which must be clean and [`HOME`] or under it.
    pub fn new(root: &str) -> Option<Self> {
        (clean(root) && within(root, HOME)).then(|| Rooted {
            root: String::from(root),
        })
    }

    pub fn root(&self) -> &str {
        &self.root
    }

    /// `path` as the caller's `Dir` opens it: relative to the root, or `None`
    /// for the root itself or a path outside it.
    pub fn relative<'a>(&self, path: &'a str) -> Option<&'a str> {
        if !clean(path) {
            return None;
        }
        path.strip_prefix(self.root.as_str())?
            .strip_prefix('/')
            .filter(|rest| !rest.is_empty())
    }
}

impl Access for Rooted {
    fn may_read(&mut self, path: &str) -> bool {
        self.relative(path).is_some()
    }
}

/// `reply` with each hit whose path `reaches` refuses taken out, its count
/// following; how it was found (by keyword alone or not) and an `err` are kept.
/// Text that is not a reply is an `err`: nothing unchecked is passed on.
pub fn recheck(reply: &str, mut reaches: impl FnMut(&str) -> bool) -> String {
    let checked = match Reply::parse(reply) {
        Some(Reply::Hits(hits)) => {
            Reply::Hits(hits.into_iter().filter(|h| reaches(&h.path)).collect())
        }
        Some(Reply::Keyword(hits)) => {
            Reply::Keyword(hits.into_iter().filter(|h| reaches(&h.path)).collect())
        }
        Some(err @ Reply::Err(_)) => err,
        None => Reply::Err(String::from(NOT_A_REPLY)),
    };
    checked.encode()
}
