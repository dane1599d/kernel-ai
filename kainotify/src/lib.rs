//! The notification centre's model (D-2, the host half). An app posts a title
//! and a body of plain text; the centre files it under the app id of the
//! caller's badge, which the kernel stamps and no payload can change. A
//! notification can do one thing: open its app ([`Entry::open`] answers with
//! the app id), so the type has no actions to forge.
//!
//! Each app has a switch and a rate; each keeps at most [`PER_APP`] notices,
//! the oldest going first, and the centre [`TOTAL`]: past that the oldest
//! notice of the app holding the most goes, so a chatty app cannot push out a
//! quiet one's only notice. Do not disturb keeps what is posted and shows none
//! of it.
//!
//! What a notice can draw is limited (no characters that draw nothing, few
//! lines, few stacked marks), but its title is still the app's own words: the
//! UI must show [`Entry::app`] in a row of its own that no title or body can
//! reach, and never take a name from the text.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod text;

pub use text::{MAX_LINES, MAX_MARKS};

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
/// Most apps the rate table holds at once: those that posted within
/// [`RATE_MS`]. Switch-offs are the person's and have no such bound.
pub const MAX_APPS: usize = 64;

/// The app id of the caller, as the kernel's badge lookup gave it. The only way
/// to post is with one, so a payload's words are never an app id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Badge<'a>(&'a str);

impl<'a> Badge<'a> {
    /// `app` as a badge. **Contract:** only the service's badge lookup (the
    /// kernel's label for the connection's process) calls this; a decoded
    /// message field never does. It checks the shape only.
    pub fn new(app: &'a str) -> Result<Self, Error> {
        if is_app_id(app) {
            Ok(Badge(app))
        } else {
            Err(Error::Badge)
        }
    }

    pub fn as_str(&self) -> &'a str {
        self.0
    }
}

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
    /// Notices of the poster's own that were dropped to make room. Others'
    /// are not told to it ([`Centre::evicted_others`]).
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
    /// Notices of other apps that posts made room by dropping.
    evicted: u64,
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

    /// `badge` posts `post` at `now_ms`, which must come from one monotonic
    /// clock, the same for every call. A clock that steps back lengthens no wait
    /// past the rate window.
    pub fn post(&mut self, badge: Badge<'_>, post: Post<'_>, now_ms: u64) -> Result<Posted, Error> {
        let badge = badge.as_str();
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
            let at = self.fullest();
            if self.entries[at].app == badge {
                dropped += 1;
            } else {
                self.evicted = self.evicted.saturating_add(1);
            }
            self.entries.remove(at);
        }
        Ok(Posted {
            id,
            dropped,
            shown: !self.dnd,
        })
    }

    /// The oldest notice of the app that holds the most (ties go to the app
    /// whose notice is older). No allocation: the entries are at most one past
    /// [`TOTAL`].
    fn fullest(&self) -> usize {
        let mut best = (0, 0);
        for (i, e) in self.entries.iter().enumerate() {
            let held = self.entries.iter().filter(|o| o.app == e.app).count();
            // Entries run oldest first, so the first with the top count wins.
            if held > best.1 {
                best = (i, held);
            }
        }
        best.0
    }

    /// Notices of other apps that posts have pushed out to keep to [`TOTAL`].
    pub fn evicted_others(&self) -> u64 {
        self.evicted
    }

    /// Counts a post against the app's window; a refused one is not counted.
    fn rate(&mut self, app: &str, now_ms: u64) -> Result<(), Error> {
        if !self.rates.contains_key(app) {
            // A new app: hold every entry to now (a clock that stepped back left
            // times in the future, and those would never pass), forget those
            // whose window has passed, then make room.
            for r in self.rates.values_mut() {
                for t in &mut r.times {
                    *t = (*t).min(now_ms);
                }
            }
            self.rates.retain(|_, r| {
                r.times
                    .last()
                    .is_some_and(|&t| now_ms.saturating_sub(t) < RATE_MS)
            });
            if self.rates.len() >= MAX_APPS {
                return Err(Error::Apps);
            }
        }
        let r = self.rates.entry(app.into()).or_default();
        // A clock that stepped back leaves times in the future: they are held
        // to now, so they still count and are out after one window.
        for t in &mut r.times {
            *t = (*t).min(now_ms);
        }
        r.times.retain(|&t| now_ms - t < RATE_MS);
        if r.times.len() >= RATE_POSTS {
            return Err(Error::Rate);
        }
        r.times.push(now_ms);
        Ok(())
    }

    /// Switches `app` on or off. Off drops what it has in the centre, and its
    /// posts are refused until it is on.
    ///
    /// The caller is the person's own settings surface, acting on the person's
    /// click; an app's own call (or a message that reaches here from an app) must
    /// never be passed on, or an app could turn itself back on after the person
    /// turned it off, or turn another app off. The id is checked for shape only.
    pub fn set_enabled(&mut self, app: &str, on: bool) -> Result<(), Error> {
        if !is_app_id(app) {
            return Err(Error::Badge);
        }
        if on {
            self.off.remove(app);
        } else if !self.off.contains(app) {
            // No bound: a switch-off is the person's, and is never refused.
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
