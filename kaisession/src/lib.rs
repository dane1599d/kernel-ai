//! A tab's session history. See [`Session`].
//!
//! The origin key is the caller's: a string that is equal for two documents
//! exactly when they are the same origin (`https://a.test:443`), and unique for
//! an opaque origin. This crate compares keys and nothing else.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod codec;

use alloc::string::String;
use alloc::vec::Vec;

pub use codec::DecodeError;

/// Most entries kept; the oldest go first.
pub const MAX_ENTRIES: usize = 50;
/// The longest URL, in bytes.
pub const MAX_URL: usize = 32 * 1024;
/// The longest origin key.
pub const MAX_ORIGIN: usize = 256;
/// The longest title kept; a longer one is cut at a character boundary.
pub const MAX_TITLE: usize = 1024;
/// The most serialized state one entry carries.
pub const MAX_STATE: usize = 1 << 20;
/// The most state all entries carry together; the oldest entries go first.
pub const MAX_TOTAL_STATE: usize = 8 << 20;

/// One entry of the history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub url: String,
    /// The caller's origin key.
    pub origin: String,
    pub title: String,
    /// The history API's serialized state, as the caller made it.
    pub state: Vec<u8>,
}

/// Why a call was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// No entry yet: there is nothing to push from or replace.
    Empty,
    /// The new URL's origin is not the current entry's (a SecurityError).
    CrossOrigin,
    /// The state is over [`MAX_STATE`] (a DataCloneError).
    StateTooBig,
    /// An empty URL, one over [`MAX_URL`], or with a control character.
    BadUrl,
    /// An empty origin key, or one over [`MAX_ORIGIN`].
    BadOrigin,
}

/// A tab's history.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Session {
    entries: Vec<Entry>,
    index: usize,
}

fn check_url(url: &str) -> Result<(), Error> {
    if url.is_empty() || url.len() > MAX_URL || url.chars().any(char::is_control) {
        return Err(Error::BadUrl);
    }
    Ok(())
}

fn check_origin(origin: &str) -> Result<(), Error> {
    if origin.is_empty() || origin.len() > MAX_ORIGIN {
        return Err(Error::BadOrigin);
    }
    Ok(())
}

/// `title` cut to [`MAX_TITLE`] bytes at a character boundary.
fn cut_title(title: &str) -> String {
    let mut end = title.len().min(MAX_TITLE);
    while !title.is_char_boundary(end) {
        end -= 1;
    }
    title[..end].into()
}

impl Session {
    pub const fn new() -> Session {
        Session {
            entries: Vec::new(),
            index: 0,
        }
    }

    /// The entries, oldest first.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The current entry's place in [`Session::entries`].
    pub fn index(&self) -> usize {
        self.index
    }

    pub fn current(&self) -> Option<&Entry> {
        self.entries.get(self.index)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn can_go_back(&self) -> bool {
        self.index > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.index + 1 < self.entries.len()
    }

    fn total_state(&self) -> usize {
        self.entries.iter().map(|e| e.state.len()).sum()
    }

    /// Drops the entries after the current one, adds `e` as the current, and
    /// trims to the caps, oldest first, never the current entry.
    fn append(&mut self, e: Entry) {
        if !self.entries.is_empty() {
            self.entries.truncate(self.index + 1);
        }
        self.entries.push(e);
        self.index = self.entries.len() - 1;
        self.trim();
    }

    fn trim(&mut self) {
        let mut total = self.total_state();
        while self.entries.len() > MAX_ENTRIES || total > MAX_TOTAL_STATE {
            // The oldest that is not the current one.
            let at = usize::from(self.index == 0);
            if at >= self.entries.len() {
                break;
            }
            total -= self.entries[at].state.len();
            self.entries.remove(at);
            if at < self.index {
                self.index -= 1;
            }
        }
    }

    /// A navigation: a new entry after the current one, the ones after dropped.
    /// It may be to any origin.
    pub fn navigate(&mut self, url: &str, origin: &str, title: &str) -> Result<(), Error> {
        check_url(url)?;
        check_origin(origin)?;
        self.append(Entry {
            url: url.into(),
            origin: origin.into(),
            title: cut_title(title),
            state: Vec::new(),
        });
        Ok(())
    }

    /// `history.pushState`: a new entry at `url` with `state`, after the
    /// current one (the ones after it dropped). `origin` is the new URL's origin
    /// key, and must be the current entry's.
    pub fn push_state(&mut self, url: &str, origin: &str, state: &[u8]) -> Result<(), Error> {
        let cur = self.checked(url, origin, state)?;
        let e = Entry {
            url: url.into(),
            origin: cur,
            title: String::new(),
            state: state.into(),
        };
        self.append(e);
        Ok(())
    }

    /// `history.replaceState`: the current entry's URL and state replaced, same
    /// origin only.
    pub fn replace_state(&mut self, url: &str, origin: &str, state: &[u8]) -> Result<(), Error> {
        self.checked(url, origin, state)?;
        let e = &mut self.entries[self.index];
        e.url = url.into();
        e.state = state.into();
        self.trim();
        Ok(())
    }

    /// The checks both state calls share; returns the current origin key.
    fn checked(&self, url: &str, origin: &str, state: &[u8]) -> Result<String, Error> {
        let cur = self.current().ok_or(Error::Empty)?;
        check_url(url)?;
        check_origin(origin)?;
        if origin != cur.origin {
            return Err(Error::CrossOrigin);
        }
        if state.len() > MAX_STATE {
            return Err(Error::StateTooBig);
        }
        Ok(cur.origin.clone())
    }

    /// Sets the current entry's title (cut to [`MAX_TITLE`]). Nothing if empty.
    pub fn set_title(&mut self, title: &str) {
        if let Some(e) = self.entries.get_mut(self.index) {
            e.title = cut_title(title);
        }
    }

    /// `history.go(delta)`, clamped to the first and last entries. Returns the
    /// new current entry, `None` when empty.
    pub fn go(&mut self, delta: i32) -> Option<&Entry> {
        let last = self.entries.len().checked_sub(1)?;
        let to = (self.index as i64 + i64::from(delta)).clamp(0, last as i64);
        self.index = to as usize;
        self.entries.get(self.index)
    }

    pub fn back(&mut self) -> Option<&Entry> {
        self.go(-1)
    }

    pub fn forward(&mut self) -> Option<&Entry> {
        self.go(1)
    }

    /// The byte form: see [`Session::decode`].
    pub fn encode(&self) -> Vec<u8> {
        codec::encode(self)
    }

    /// Restores a session from [`Session::encode`]'s bytes. The checksum (CRC-32,
    /// unkeyed) catches damage, not a forger; so every cap is checked again, and
    /// nothing is allocated for a count the bytes cannot hold.
    pub fn decode(bytes: &[u8]) -> Result<Session, DecodeError> {
        codec::decode(bytes)
    }

    pub(crate) fn from_parts(entries: Vec<Entry>, index: usize) -> Session {
        Session { entries, index }
    }
}
