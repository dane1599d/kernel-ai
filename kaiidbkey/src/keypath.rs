//! Key paths: the spec's "valid key path".

use alloc::string::String;
use alloc::vec::Vec;

use crate::ident::{is_part, is_start};

/// A valid key path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyPath {
    /// One string.
    One(Path),
    /// A non-empty list of strings; the key is the array of what each gives.
    List(Vec<Path>),
}

/// One valid key path string: `""` (the value itself), an identifier, or
/// identifiers joined by `.` (`a.b.c`). An identifier is ECMAScript's
/// IdentifierName (reserved words such as `if` and `class` are allowed): `$`,
/// `_` or an ID_Start character (a letter), then those, ZWNJ, ZWJ and the rest
/// of ID_Continue (digits, combining marks, connectors), read on code points
/// (a pair of surrogates is one), so `1a`, `a b`, `a-b` and a lone surrogate
/// are refused. The escape form `\u0061` for `a` is refused too, as browsers
/// do. ID_Start and ID_Continue are Unicode's, exactly (`ident.rs` says from
/// which table).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Path(String);

/// Why a key path is not valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathError {
    /// A list with no paths.
    EmptyList,
    /// Two periods in a row, or one first or last (`a..b`, `.a`, `a.`).
    EmptyIdentifier,
    /// An identifier that starts with what may only follow (`1a`, ZWJ).
    BadStart,
    /// A character in no identifier: a space, `-`, `\`, a lone surrogate...
    BadChar,
}

/// Checks a path given as code points (an unpaired surrogate as `Err`).
fn check(chars: impl Iterator<Item = Result<char, ()>>) -> Result<(), PathError> {
    // At the start of an identifier, and whether anything came yet.
    let (mut first, mut any) = (true, false);
    for c in chars {
        any = true;
        let c = c.map_err(|()| PathError::BadChar)?;
        if c == '.' {
            if first {
                return Err(PathError::EmptyIdentifier);
            }
            first = true;
        } else if first {
            if !is_start(c) {
                return Err(if is_part(c) {
                    PathError::BadStart
                } else {
                    PathError::BadChar
                });
            }
            first = false;
        } else if !is_part(c) {
            return Err(PathError::BadChar);
        }
    }
    if any && first {
        return Err(PathError::EmptyIdentifier);
    }
    Ok(())
}

impl Path {
    pub fn parse(s: &str) -> Result<Path, PathError> {
        check(s.chars().map(Ok))?;
        Ok(Path(String::from(s)))
    }

    /// A path from UTF-16 code units, as a page gives it.
    pub fn parse_utf16(units: &[u16]) -> Result<Path, PathError> {
        check(char::decode_utf16(units.iter().copied()).map(|c| c.map_err(|_| ())))?;
        // Checked: every unit is paired.
        Ok(Path(
            char::decode_utf16(units.iter().copied())
                .flatten()
                .collect(),
        ))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The empty path: the key is the value itself.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The identifiers in order; none for the empty path.
    pub fn identifiers(&self) -> impl Iterator<Item = &str> {
        self.0.split('.').filter(|s| !s.is_empty())
    }
}

impl KeyPath {
    /// One string key path.
    pub fn parse(s: &str) -> Result<KeyPath, PathError> {
        Path::parse(s).map(KeyPath::One)
    }

    /// A list key path: at least one string, each valid (`""` among them).
    pub fn list<S: AsRef<str>>(items: &[S]) -> Result<KeyPath, PathError> {
        if items.is_empty() {
            return Err(PathError::EmptyList);
        }
        let paths = items
            .iter()
            .map(|s| Path::parse(s.as_ref()))
            .collect::<Result<_, _>>()?;
        Ok(KeyPath::List(paths))
    }
}
