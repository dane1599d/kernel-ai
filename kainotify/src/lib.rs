//! The notification centre's model (D-2, the host half). An app posts a title
//! and a body of plain text; the centre files it under the app id of the
//! caller's badge, which the kernel stamps and no payload can change. A
//! notification can do one thing: open its app ([`Entry::open`] answers with
//! the app id), so the type has no actions to forge.
//!
//! Each app has a switch and a rate; each keeps at most [`PER_APP`] notices
//! and the centre [`TOTAL`], the oldest going first. Do not disturb keeps
//! what is posted and shows none of it.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod text;

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;

/// Most characters of a title.
pub const MAX_TITLE: usize = 80;
/// Most characters of a body.
pub const MAX_BODY: usize = 1024;
/// Most bytes of an app id.
pub const MAX_APP: usize = 32;
/// Most notices one app keeps.
pub const PER_APP: usize = 20;
/// Most notices the centre keeps.
pub const TOTAL: usize = 100;
/// Posts an app may make in one [`RATE_MS`].
pub const RATE_POSTS: usize = 5;
/// The window the rate counts in.
pub const RATE_MS: u64 = 10_000;
/// Most apps the centre tracks (switched off, or posted lately).
pub const MAX_APPS: usize = 64;

/// What an app posts: plain text, and nothing that says who it is.
#[derive(Clone, Copy, Debug)]
pub struct Post<'a> {
    pub title: &'a str,
    pub body: &'a str,
}

/// One notice in the centre.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: u64,
    /// The badge's app id.
    pub app: String,
    pub title: String,
    pub body: String,
    pub at_ms: u64,
}

/// What a notice does when it is used: open this app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Open {
    pub app: String,
}

/// Why a post or a change was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The badge is not a plain app id.
    Badge,
    /// Nothing of a title is left once it is cleaned.
    Title,
    /// The app is switched off.
    Off,
    /// The app posted too fast.
    Rate,
    /// More apps than the centre tracks.
    Apps,
    /// No such notice.
    NoEntry,
}

/// What a post came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Posted {
    pub id: u64,
    /// Notices dropped to make room.
    pub dropped: usize,
    /// Whether it may be shown now (Do not disturb says not).
    pub shown: bool,
}

#[derive(Debug, Default)]
struct Rate {
    /// Times of the last posts, oldest first.
    times: Vec<u64>,
}

/// The centre.
#[derive(Debug, Default)]
pub struct Centre {
    entries: Vec<Entry>,
    next: u64,
    off: BTreeSet<String>,
    rates: BTreeMap<String, Rate>,
    dnd: bool,
}

/// Whether `badge` is an app id: 1 to [`MAX_APP`] of a-z, 0-9, `-` and `_`.
pub fn is_app_id(badge: &str) -> bool {
    !badge.is_empty()
        && badge.len() <= MAX_APP
        && badge
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

impl Centre {
    pub fn new() -> Self {
        Self::default()
    }

    /// `badge` (the caller's, from the kernel) posts `post` at `now_ms`.
    pub fn post(&mut self, badge: &str, post: Post<'_>, now_ms: u64) -> Result<Posted, Error> {
        if !is_app_id(badge) {
            return Err(Error::Badge);
        }
        if self.off.contains(badge) {
            return Err(Error::Off);
        }
        let title = text::title(post.title, MAX_TITLE);
        if title.trim().is_empty() {
            return Err(Error::Title);
        }
        self.rate(badge, now_ms)?;
        let body = text::body(post.body, MAX_BODY);
        let id = self.next;
        self.next += 1;
        self.entries.push(Entry {
            id,
            app: badge.into(),
            title,
            body,
            at_ms: now_ms,
        });
        let mut dropped = 0;
        while self.entries.iter().filter(|e| e.app == badge).count() > PER_APP {
            let at = self.entries.iter().position(|e| e.app == badge);
            self.entries.remove(at.unwrap_or(0));
            dropped += 1;
        }
        while self.entries.len() > TOTAL {
            self.entries.remove(0);
            dropped += 1;
        }
        Ok(Posted {
            id,
            dropped,
            shown: !self.dnd,
        })
    }

    /// Counts a post against the app's window; a refused one is not counted.
    fn rate(&mut self, app: &str, now_ms: u64) -> Result<(), Error> {
        if !self.rates.contains_key(app) {
            // A new app: forget those whose window has passed, then make room.
            self.rates.retain(|_, r| {
                r.times
                    .last()
                    .is_some_and(|&t| now_ms.saturating_sub(t) < RATE_MS)
            });
            if self.rates.len() + self.off.len() >= MAX_APPS {
                return Err(Error::Apps);
            }
        }
        let r = self.rates.entry(app.into()).or_default();
        // A clock that stepped back leaves times in the future: they count.
        r.times.retain(|&t| now_ms.saturating_sub(t) < RATE_MS);
        if r.times.len() >= RATE_POSTS {
            return Err(Error::Rate);
        }
        r.times.push(now_ms);
        Ok(())
    }

    /// Switches `app` on or off. Off drops what it has in the centre, and its
    /// posts are refused until it is on.
    pub fn set_enabled(&mut self, app: &str, on: bool) -> Result<(), Error> {
        if !is_app_id(app) {
            return Err(Error::Badge);
        }
        if on {
            self.off.remove(app);
        } else if !self.off.contains(app) {
            if self.off.len() >= MAX_APPS {
                return Err(Error::Apps);
            }
            self.off.insert(app.into());
            self.entries.retain(|e| e.app != app);
        }
        Ok(())
    }

    pub fn enabled(&self, app: &str) -> bool {
        !self.off.contains(app)
    }

    /// Do not disturb: posts are kept and none is shown.
    pub fn set_dnd(&mut self, on: bool) {
        self.dnd = on;
    }

    pub fn dnd(&self) -> bool {
        self.dnd
    }

    /// What may be shown now, oldest first: nothing under Do not disturb.
    pub fn shown(&self) -> &[Entry] {
        if self.dnd { &[] } else { &self.entries }
    }

    /// Everything held, oldest first, whatever Do not disturb says.
    pub fn held(&self) -> &[Entry] {
        &self.entries
    }

    /// The person dismisses one notice.
    pub fn dismiss(&mut self, id: u64) -> Result<(), Error> {
        let at = self
            .entries
            .iter()
            .position(|e| e.id == id)
            .ok_or(Error::NoEntry)?;
        self.entries.remove(at);
        Ok(())
    }

    /// The person uses a notice: it goes, and the app it names is to open.
    pub fn open(&mut self, id: u64) -> Result<Open, Error> {
        let at = self
            .entries
            .iter()
            .position(|e| e.id == id)
            .ok_or(Error::NoEntry)?;
        let e = self.entries.remove(at);
        Ok(Open { app: e.app })
    }

    /// Clears every notice. Switches, Do not disturb and the rates stand, so a
    /// flood goes on being limited.
    pub fn clear_all(&mut self) {
        self.entries.clear();
    }
}
