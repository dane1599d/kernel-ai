//! What a drag carries, checked once when the button goes down.

use alloc::string::String;
use alloc::vec::Vec;

/// Most bytes of text.
pub const MAX_TEXT: usize = 1 << 20;
/// Most files in a list.
pub const MAX_FILES: usize = 256;
/// Most bytes of one path (the file door's own limit).
pub const MAX_PATH: usize = 255;
/// Where a dragged file may be.
pub const HOME: &str = "/home/user/";

/// What kind of thing a drag carries; all a hovered window is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Files,
}

/// The data of a drag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Offer {
    Text(String),
    /// Absolute paths under [`HOME`].
    Files(Vec<String>),
}

/// Why an offer is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// No text, or no files.
    Empty,
    /// Text has a NUL.
    Nul,
    /// Text or the file list is over its cap.
    TooBig,
    /// A path is not one a transfer names.
    Path,
}

impl Offer {
    pub fn kind(&self) -> Kind {
        match self {
            Offer::Text(_) => Kind::Text,
            Offer::Files(_) => Kind::Files,
        }
    }

    /// Checks the offer against the caps and the path rule.
    pub fn check(&self) -> Result<(), Refused> {
        match self {
            Offer::Text(t) if t.is_empty() => Err(Refused::Empty),
            Offer::Text(t) if t.len() > MAX_TEXT => Err(Refused::TooBig),
            Offer::Text(t) if t.contains('\0') => Err(Refused::Nul),
            Offer::Text(_) => Ok(()),
            Offer::Files(f) if f.is_empty() => Err(Refused::Empty),
            Offer::Files(f) if f.len() > MAX_FILES => Err(Refused::TooBig),
            Offer::Files(f) => f.iter().try_for_each(|p| path_ok(p)),
        }
    }
}

/// The file door's rule (`deskcore::files::check_path`): absolute, under
/// [`HOME`], plain segments (no empty, `.` or `..`), no whitespace, colon,
/// backslash or control character, at most [`MAX_PATH`] bytes. Also nothing
/// that draws nothing (textsafe), the prepended marks of Arabic names apart, as
/// the clipboard's file lists have it.
fn path_ok(p: &str) -> Result<(), Refused> {
    if p.len() > MAX_PATH {
        return Err(Refused::Path);
    }
    let Some(rest) = p.strip_prefix(HOME) else {
        return Err(Refused::Path);
    };
    let bad = |c: char| {
        c.is_whitespace()
            || c.is_control()
            || c == ':'
            || c == '\\'
            || (textsafe::draws_nothing(c) && !textsafe::prepended_mark(c))
    };
    if rest.is_empty()
        || rest.chars().any(bad)
        || rest
            .split('/')
            .any(|s| s.is_empty() || s == "." || s == "..")
    {
        return Err(Refused::Path);
    }
    Ok(())
}
