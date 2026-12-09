//! "Open with" (D-4, the host half). Packages declare the file types they
//! open ([`Registry::add`]); the person sets defaults in Settings
//! ([`Registry::set_default`]); a file resolves to its default app, or to the
//! list to choose from ([`Registry::resolve`]).
//!
//! **What the content is wins over the extension.** [`Facts::sniffed`] is the
//! *essence* of what kaisniff found (`type/subtype`, from
//! `Verdict::essence()`: no parameters, not the serialized header), and
//! [`Facts::ext`] is kaisniff's `check_extension` as a three-way answer. A
//! `photo.jpg` that is HTML is looked up as HTML. Whenever the content and the
//! name disagree, the answer is [`Action::Ask`] with the sniffed type's list,
//! [`Resolution::mismatch`] set, and the default (if any) only as
//! [`Resolution::suggested`]. An extension kaisniff does not know
//! ([`ExtVerdict::Unknown`]: `exe`, `sh`, `epub`...) is held to the same
//! rule: if the content is a strong type and none of the extension's apps
//! declare it (none installed at all included), that is a mismatch too, and an
//! extension's default that does not itself declare the content's type is not
//! opened without asking.
//!
//! **Weak sniffs.** `text/plain`, `application/zip` and `text/xml` say little:
//! every text file, every unrefined zip. When the extension does not
//! disagree, its key is tried first, so `.md`, `.py`, `.docx` and `.epub` keep
//! their own defaults.
//!
//! **Names.** The extension is the text after the last `.`, in any case, and
//! only that: `a.jpg.exe` is `exe`. A name whose end is not a plain extension
//! has none, never an earlier one. A name dressed as another type (a trailing
//! dot, space or invisible character, a look-alike dot, look-alike letters,
//! alone or together) is [`Resolution::spoofed`], and one with a bidirectional
//! control is [`Resolution::bidi`]: both always ask, and the shell is to warn.
//!
//! **Defaults** are checked against the installed packages, not the list: a
//! default is used only if its app is installed and declares the key. One
//! that is not is [`Resolution::stale_default`], and the answer asks with the
//! first key's list. The list puts the default first, then the rest by id;
//! otherwise `apps[0]` is not a recommendation.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod name;

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

pub use name::{
    BadName, MAX_EXT, MAX_MIME, MAX_NAME, NameInfo, claim_ext, claim_mime, extension, inspect,
};

/// Most packages.
pub const MAX_PACKAGES: usize = 256;
/// Most extensions, and most MIME types, a package keeps.
pub const MAX_CLAIMS: usize = 64;
/// A package with more than this many extensions, or this many types, is
/// refused whole: twice [`MAX_CLAIMS`], the room for malformed ones to be
/// dropped.
pub const MAX_OFFERED: usize = 2 * MAX_CLAIMS;
/// Most defaults.
pub const MAX_DEFAULTS: usize = 1024;
/// Most apps in a list.
pub const MAX_LIST: usize = 32;
/// Most bytes of an app id.
pub const MAX_APP: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Repr {
    Ext(String),
    Mime(String),
}

/// A kind of file a default is set for: a lower-case extension or a
/// lower-case `type/subtype`. Only the constructors make one, so every key
/// has passed the claim rules.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key(Repr);

impl Key {
    /// The key for the extension `ext` (any case), if it is a plain one.
    pub fn ext(ext: &str) -> Option<Key> {
        claim_ext(ext).map(|e| Key(Repr::Ext(e)))
    }

    /// The key for the type `mime` (any case), if it is one.
    pub fn mime(mime: &str) -> Option<Key> {
        claim_mime(mime).map(|m| Key(Repr::Mime(m)))
    }

    pub fn is_ext(&self) -> bool {
        matches!(self.0, Repr::Ext(_))
    }

    /// The extension (no dot) or the type.
    pub fn as_str(&self) -> &str {
        match &self.0 {
            Repr::Ext(s) | Repr::Mime(s) => s,
        }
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
    /// More packages than the registry holds.
    Packages,
    /// No installed app declares the key.
    NotDeclared,
    /// More defaults than the registry holds.
    Defaults,
    /// A package offering more than [`MAX_OFFERED`] extensions or types.
    TooMany,
}

/// What a package's claims came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Added {
    pub kept: usize,
    /// Claims left out: malformed (`""`, `"*"`, a dot, a space, a wildcard),
    /// repeated, or past [`MAX_CLAIMS`] of a kind.
    pub dropped: usize,
}

#[derive(Debug, Default)]
struct Package {
    exts: Vec<String>,
    mimes: Vec<String>,
}

impl Package {
    fn declares(&self, key: &Key) -> bool {
        match &key.0 {
            Repr::Ext(e) => self.exts.contains(e),
            Repr::Mime(m) => self.mimes.contains(m),
        }
    }
}

/// kaisniff's `check_extension`, as the caller passes it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExtVerdict {
    /// The extension names the type the content is.
    Agrees,
    /// It names another.
    Disagrees,
    /// kaisniff does not know the extension (`Unknown`), or there was none.
    #[default]
    Unknown,
}

/// What the caller knows of a file besides its name.
#[derive(Clone, Copy, Debug, Default)]
pub struct Facts<'a> {
    /// The essence kaisniff gave for the content (`type/subtype` only, from
    /// `Verdict::essence()`), if it was sniffed.
    pub sniffed: Option<&'a str>,
    pub ext: ExtVerdict,
}

/// What to do with the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Open it in this app: a default, with nothing amiss.
    Open(String),
    /// Ask: the list is the choice.
    Ask,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolution {
    pub action: Action,
    /// The apps that declare the type, at most [`MAX_LIST`]: the default first
    /// if there is one, then by id. Otherwise `apps[0]` is not a recommendation.
    pub apps: Vec<String>,
    /// The default, when the answer asks all the same (a mismatch, a spoofed
    /// name): the shell may show it as the usual choice.
    pub suggested: Option<String>,
    /// The content and the name disagree: the list is for the content's type.
    pub mismatch: bool,
    /// The name is dressed as another type, and always asks.
    pub spoofed: bool,
    /// The name has a bidirectional control, and always asks.
    pub bidi: bool,
    /// A default was set for the type and could not be used.
    pub stale_default: bool,
    /// What the list is for: the content's type on a mismatch (even with no
    /// app for it), else the key that decided.
    pub key: Option<Key>,
    /// The key from the content, and from the extension, as read.
    pub sniffed: Option<Key>,
    pub ext: Option<Key>,
}

/// Types that say little about a file.
fn weak(key: &Key) -> bool {
    matches!(key.as_str(), "text/plain" | "application/zip" | "text/xml") && !key.is_ext()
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
    /// plain, or repeat, or pass the cap of a kind are dropped and counted. A
    /// package offering more than [`MAX_OFFERED`] of a kind is refused whole.
    ///
    /// There is no install identity here: an id names whatever was added under
    /// it last, and its defaults stay. The host must [`remove`](Self::remove)
    /// before it installs a *different* package under an id that is taken, and
    /// call `add` over it only for an update of the same one.
    pub fn add(&mut self, app: &str, exts: &[&str], mimes: &[&str]) -> Result<Added, Error> {
        if !is_app_id(app) {
            return Err(Error::App);
        }
        if exts.len() > MAX_OFFERED || mimes.len() > MAX_OFFERED {
            return Err(Error::TooMany);
        }
        if !self.packages.contains_key(app) && self.packages.len() >= MAX_PACKAGES {
            return Err(Error::Packages);
        }
        let mut pkg = Package::default();
        let mut dropped = 0;
        for raw in exts {
            match claim_ext(raw) {
                Some(e) if !pkg.exts.contains(&e) && pkg.exts.len() < MAX_CLAIMS => {
                    pkg.exts.push(e)
                }
                _ => dropped += 1,
            }
        }
        for raw in mimes {
            match claim_mime(raw) {
                Some(m) if !pkg.mimes.contains(&m) && pkg.mimes.len() < MAX_CLAIMS => {
                    pkg.mimes.push(m)
                }
                _ => dropped += 1,
            }
        }
        let kept = pkg.exts.len() + pkg.mimes.len();
        self.packages.insert(app.into(), pkg);
        Ok(Added { kept, dropped })
    }

    /// Removes `app` and the defaults that name it, so a different package
    /// installed under the same id starts with none. (An update is an
    /// [`add`](Self::add) over it, and keeps them.)
    pub fn remove(&mut self, app: &str) -> bool {
        self.defaults.retain(|_, a| a != app);
        self.packages.remove(app).is_some()
    }

    /// The person chooses `app` for `key`: it must be installed and declare it.
    pub fn set_default(&mut self, key: Key, app: &str) -> Result<(), Error> {
        if !is_app_id(app) {
            return Err(Error::App);
        }
        if !self.declares(app, &key) {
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

    fn declares(&self, app: &str, key: &Key) -> bool {
        self.packages.get(app).is_some_and(|p| p.declares(key))
    }

    /// Every installed app declaring `key`, by id.
    fn declaring<'a>(&'a self, key: &'a Key) -> impl Iterator<Item = &'a String> + 'a {
        self.packages
            .iter()
            .filter(move |(_, p)| p.declares(key))
            .map(|(id, _)| id)
    }

    /// The answer for the file `name` with what is known of it.
    pub fn resolve(&self, name: &str, facts: Facts<'_>) -> Result<Resolution, BadName> {
        let info = inspect(name)?;
        let ext = info.ext.as_deref().and_then(Key::ext);
        let sniffed = facts
            .sniffed
            .and_then(Key::mime)
            .filter(|k| !name::generic(k.as_str()));
        let mut mismatch = false;
        // The keys to try, first to last.
        let mut order: Vec<&Key> = Vec::new();
        match (&sniffed, &ext) {
            (None, ext) => {
                // Nothing usable from the content: the extension, unless it
                // was said to name another type, which asks.
                mismatch = facts.ext == ExtVerdict::Disagrees;
                order.extend(ext.as_ref());
            }
            (Some(s), ext) => {
                let weak_sniff = weak(s);
                if facts.ext == ExtVerdict::Disagrees {
                    mismatch = true;
                    order.push(s);
                } else if weak_sniff && ext.is_some() {
                    order.extend(ext.as_ref());
                    order.push(s);
                } else {
                    if !weak_sniff
                        && facts.ext == ExtVerdict::Unknown
                        && let Some(e) = ext
                    {
                        // kaisniff does not know this extension: it is a
                        // mismatch if none of its apps (none at all, too)
                        // open this content.
                        if !self.declaring(e).any(|a| self.declares(a, s)) {
                            mismatch = true;
                        }
                    }
                    order.push(s);
                    if !mismatch {
                        order.extend(ext.as_ref());
                    }
                }
            }
        }
        // The first key with a default decides: a good one is the answer, a
        // stale one asks. Without a default, the first key with apps is the list.
        let mut chosen: Option<(&Key, &String)> = None;
        let mut stale = false;
        let mut list_key: Option<&Key> = None;
        for key in order {
            if let Some(app) = self.defaults.get(key) {
                list_key = Some(key);
                if self.declares(app, key) {
                    chosen = Some((key, app));
                } else {
                    stale = true;
                }
                break;
            }
            if list_key.is_none() && self.declaring(key).next().is_some() {
                list_key = Some(key);
            }
        }
        // An extension's default kaisniff cannot vouch for must open the
        // content's type too, or it asks.
        if !mismatch
            && facts.ext == ExtVerdict::Unknown
            && let (Some((key, app)), Some(s)) = (chosen, &sniffed)
            && key.is_ext()
            && !weak(s)
            && !self.declares(app, s)
        {
            mismatch = true;
        }
        let shown = if mismatch {
            sniffed.as_ref().or(list_key)
        } else {
            list_key
        };
        let mut apps: Vec<String> = Vec::new();
        if let Some(key) = shown {
            if let Some((_, d)) = chosen.filter(|(k, _)| *k == key) {
                apps.push(d.clone());
            }
            for id in self.declaring(key) {
                if apps.len() >= MAX_LIST {
                    break;
                }
                if !apps.contains(id) {
                    apps.push(id.clone());
                }
            }
        }
        let force = info.spoofed || info.bidi;
        let default = chosen
            .filter(|(k, _)| Some(*k) == shown)
            .map(|(_, a)| a.clone());
        let (action, suggested) = match default {
            Some(app) if !mismatch && !force => (Action::Open(app), None),
            other => (Action::Ask, other),
        };
        Ok(Resolution {
            action,
            apps,
            suggested,
            mismatch,
            spoofed: info.spoofed,
            bidi: info.bidi,
            stale_default: stale,
            key: shown.cloned(),
            sniffed,
            ext,
        })
    }
}
