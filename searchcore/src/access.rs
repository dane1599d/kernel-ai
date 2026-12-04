//! The caller's own `Dir` at query time (S3c; condition 5 of the S3 design).
//!
//! A caller sends its `Dir` with the query, and `fs` says which folder under
//! [`HOME`] it is (`kai-fs 1`'s `Within`, asked by the OS half on search's own
//! home folder): a handle `fs` did not issue, or one on another volume, names
//! none. The query is then ranked over that folder alone ([`Rooted`], the
//! [`crate::Access`]'s path filter), and each hit is checked through the
//! caller's own `Dir` as the very file the index holds there while the limit
//! fills ([`crate::Access::reaches`]).

use alloc::string::String;
use semindex::scope::{HOME, clean, within};

/// The folder a caller's `Dir` is rooted at, as `fs` named it: it may read
/// that folder and what is under it, by whole path components, nothing else.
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

    /// [`HOME`], or the folder `fs`'s `Within` named beneath it: `""` is the
    /// home folder itself.
    pub fn under_home(within: &str) -> Option<Self> {
        match within {
            "" => Self::new(HOME),
            rest => Self::new(&alloc::format!("{HOME}/{rest}")),
        }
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

    /// Whether `path` is under the root: the filter before ranking.
    pub fn may_read(&self, path: &str) -> bool {
        self.relative(path).is_some()
    }
}
