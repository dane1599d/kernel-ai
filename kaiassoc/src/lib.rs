//! "Open with" (D-4, the host half). Packages declare the file types they
//! open ([`Registry::add`]); the person sets defaults in Settings
//! ([`Registry::set_default`]); a file resolves to its default app and the
//! list to choose from ([`Registry::resolve`]).
//!
//! What the content is, as kaisniff sniffed it, wins over the extension: a
//! `photo.jpg` that is HTML is looked up as HTML, and the answer says the two
//! disagree. The extension is the text after the last `.`, in any case, and
//! only that: `a.jpg.exe` is `exe`, and a name whose end is not a plain
//! extension has none. A default that names an app that is gone, or one that
//! no longer declares the type, is not used: the answer is to ask.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod name;

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

pub use name::{BadName, MAX_EXT, MAX_MIME, MAX_NAME, claim_ext, claim_mime, extension};

/// Most packages.
pub const MAX_PACKAGES: usize = 256;
/// Most extensions, and most MIME types, a package keeps.
pub const MAX_CLAIMS: usize = 64;
/// Most defaults.
pub const MAX_DEFAULTS: usize = 1024;
/// Most apps in a list.
pub const MAX_LIST: usize = 32;
/// Most bytes of an app id.
pub const MAX_APP: usize = 32;

/// A kind of file a default is set for.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Key {
    /// A lower-case extension, no dot.
    Ext(String),
    /// A lower-case `type/subtype`.
    Mime(String),
}

impl Key {
    /// The key for the extension `ext` (any case), if it is a plain one.
    pub fn ext(ext: &str) -> Option<Key> {
        claim_ext(ext).map(Key::Ext)
    }

    /// The key for the type `mime` (any case), if it is one.
    pub fn mime(mime: &str) -> Option<Key> {
        claim_mime(mime).map(Key::Mime)
    }
}

/// Whether `id` is an app id: 1 to [`MAX_APP`] of a-z, 0-9, `-` and `_`.
pub fn is_app_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_APP
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// Why a change was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Not an app id.
    App,
    /// Not a package: more than the registry holds.
    Packages,
    /// Not a key.
    Key,
    /// No installed app declares the key.
    NotDeclared,
    /// More defaults than the registry holds.
    Defaults,
}

/// What a package's claims came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Added {
    pub kept: usize,
    /// Claims left out: malformed (`""`, `"*"`, a dot, a space, a wildcard),
    /// repeated, or past [`MAX_CLAIMS`].
    pub dropped: usize,
}

#[derive(Debug, Default)]
struct Package {
    exts: Vec<String>,
    mimes: Vec<String>,
}

impl Package {
    fn declares(&self, key: &Key) -> bool {
        match key {
            Key::Ext(e) => self.exts.contains(e),
            Key::Mime(m) => self.mimes.contains(m),
        }
    }
}

/// What the caller knows of a file besides its name.
#[derive(Clone, Copy, Debug, Default)]
pub struct Facts<'a> {
    /// The essence kaisniff gave for the content, if it was sniffed.
    pub sniffed: Option<&'a str>,
    /// kaisniff's `check_extension` said the extension names another type.
    pub ext_disagrees: bool,
}

/// What to do with the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Open it in this app.
    Open(String),
    /// Ask: the list is the choice.
    Ask,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolution {
    pub action: Action,
    /// The apps that declare the type, by id, at most [`MAX_LIST`].
    pub apps: Vec<String>,
    /// The sniffed type and the extension disagree: the list is for the
    /// sniffed type, and the person is to be told.
    pub mismatch: bool,
    /// A default was set for the type and could not be used.
    pub stale_default: bool,
    /// What the list is for.
    pub key: Option<Key>,
}

#[derive(Debug, Default)]
pub struct Registry {
    packages: BTreeMap<String, Package>,
    defaults: BTreeMap<Key, String>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Installs (or replaces) `app` with what it opens. Claims that are not
    /// plain, or repeat, or pass the cap are dropped and counted.
    pub fn add(&mut self, app: &str, exts: &[&str], mimes: &[&str]) -> Result<Added, Error> {
        if !is_app_id(app) {
            return Err(Error::App);
        }
        if !self.packages.contains_key(app) && self.packages.len() >= MAX_PACKAGES {
            return Err(Error::Packages);
        }
        let mut pkg = Package::default();
        let mut dropped = 0;
        // The caller's slices are read only as far as the cap needs.
        for raw in exts.iter().take(2 * MAX_CLAIMS) {
            match claim_ext(raw) {
                Some(e) if !pkg.exts.contains(&e) && pkg.exts.len() < MAX_CLAIMS => {
                    pkg.exts.push(e)
                }
                _ => dropped += 1,
            }
        }
        for raw in mimes.iter().take(2 * MAX_CLAIMS) {
            match claim_mime(raw) {
                Some(m) if !pkg.mimes.contains(&m) && pkg.mimes.len() < MAX_CLAIMS => {
                    pkg.mimes.push(m)
                }
                _ => dropped += 1,
            }
        }
        dropped += exts.len().saturating_sub(2 * MAX_CLAIMS);
        dropped += mimes.len().saturating_sub(2 * MAX_CLAIMS);
        let kept = pkg.exts.len() + pkg.mimes.len();
        self.packages.insert(app.into(), pkg);
        Ok(Added { kept, dropped })
    }

    /// Removes `app`. Defaults naming it stay as Settings holds them, and are
    /// not used.
    pub fn remove(&mut self, app: &str) -> bool {
        self.packages.remove(app).is_some()
    }

    /// The person chooses `app` for `key`: it must be installed and declare it.
    pub fn set_default(&mut self, key: Key, app: &str) -> Result<(), Error> {
        if !is_app_id(app) {
            return Err(Error::App);
        }
        if !self.packages.get(app).is_some_and(|p| p.declares(&key)) {
            return Err(Error::NotDeclared);
        }
        self.put_default(key, app)
    }

    /// Settings read back: kept as it was, even for an app that is gone or a
    /// type no package declares, and checked only when a file is resolved.
    pub fn restore_default(&mut self, key: Key, app: &str) -> Result<(), Error> {
        if !is_app_id(app) {
            return Err(Error::App);
        }
        self.put_default(key, app)
    }

    fn put_default(&mut self, key: Key, app: &str) -> Result<(), Error> {
        if !self.defaults.contains_key(&key) && self.defaults.len() >= MAX_DEFAULTS {
            return Err(Error::Defaults);
        }
        self.defaults.insert(key, app.into());
        Ok(())
    }

    pub fn clear_default(&mut self, key: &Key) -> bool {
        self.defaults.remove(key).is_some()
    }

    pub fn default_for(&self, key: &Key) -> Option<&str> {
        self.defaults.get(key).map(String::as_str)
    }

    fn handlers(&self, key: &Key) -> Vec<String> {
        self.packages
            .iter()
            .filter(|(_, p)| p.declares(key))
            .map(|(id, _)| id.clone())
            .take(MAX_LIST)
            .collect()
    }

    /// The answer for the file `name` with what is known of it.
    pub fn resolve(&self, name: &str, facts: Facts<'_>) -> Result<Resolution, BadName> {
        let ext = extension(name)?.map(Key::Ext);
        let sniffed = facts
            .sniffed
            .and_then(claim_mime)
            .filter(|m| !name::generic(m))
            .map(Key::Mime);
        // The sniffed type first. The extension stands in only when the
        // content said nothing, or said what the extension agrees with.
        let mismatch = sniffed.is_some() && facts.ext_disagrees;
        let mut order: Vec<Key> = Vec::new();
        order.extend(sniffed);
        if !mismatch {
            order.extend(ext);
        }
        let mut first = None;
        let mut stale = false;
        for key in order {
            let apps = self.handlers(&key);
            if let Some(app) = self.defaults.get(&key) {
                if apps.contains(app) {
                    return Ok(Resolution {
                        action: Action::Open(app.clone()),
                        apps,
                        mismatch,
                        stale_default: stale,
                        key: Some(key),
                    });
                }
                stale = true;
            }
            if first.is_none() && !apps.is_empty() {
                first = Some((key, apps));
            }
        }
        let (key, apps) = match first {
            Some((k, a)) => (Some(k), a),
            None => (None, Vec::new()),
        };
        Ok(Resolution {
            action: Action::Ask,
            apps,
            mismatch,
            stale_default: stale,
            key,
        })
    }
}
