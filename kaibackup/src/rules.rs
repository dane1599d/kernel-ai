//! What a path, a target and the tree of entries may be; shared by the writer
//! and the reader so that neither accepts what the other refuses.

use alloc::collections::BTreeMap;
use alloc::string::String;

use crate::{Error, Limits};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum K {
    Dir,
    File,
    Link,
}

fn name_ok(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 255
        && n != "."
        && n != ".."
        && !n.bytes().any(|b| b < 0x20 || b == 0x7F || b == b'\\')
}

/// The number of names, if `p` is a good path.
fn path_depth(p: &str, lim: &Limits) -> Option<usize> {
    if p.is_empty() || p.len() > lim.path_cap() {
        return None;
    }
    let mut n = 0;
    for name in p.split('/') {
        if !name_ok(name) {
            return None;
        }
        n += 1;
    }
    Some(n)
}

/// A target: `..` names (at most `depth`, the symlink's directory's depth),
/// then plain names.
fn target_ok(t: &str, depth: usize, lim: &Limits) -> bool {
    if t.is_empty() || t.len() > lim.path_cap() {
        return false;
    }
    let mut ups = 0;
    let mut plain = false;
    for name in t.split('/') {
        if name == ".." {
            if plain {
                return false;
            }
            ups += 1;
        } else if name_ok(name) {
            plain = true;
        } else {
            return false;
        }
    }
    ups <= depth
}

pub(crate) struct Tree {
    m: BTreeMap<String, K>,
    fold: bool,
}

impl Tree {
    pub(crate) fn new(fold: bool) -> Self {
        Tree {
            m: BTreeMap::new(),
            fold,
        }
    }

    fn key(&self, p: &str) -> String {
        if self.fold {
            p.to_ascii_lowercase()
        } else {
            p.into()
        }
    }

    /// Checks and records one entry.
    pub(crate) fn add(
        &mut self,
        path: &str,
        k: K,
        target: Option<&str>,
        lim: &Limits,
    ) -> Result<(), Error> {
        let depth = path_depth(path, lim).ok_or(Error::BadPath)?;
        if let Some(t) = target
            && !target_ok(t, depth - 1, lim)
        {
            return Err(Error::BadTarget);
        }
        let key = self.key(path);
        if let Some((parent, _)) = key.rsplit_once('/') {
            match self.m.get(parent) {
                Some(K::Dir) => {}
                Some(K::File) => return Err(Error::UnderFile),
                Some(K::Link) => return Err(Error::ThroughSymlink),
                None => return Err(Error::MissingParent),
            }
        }
        if self.m.contains_key(&key) {
            return Err(Error::Duplicate);
        }
        self.m.insert(key, k);
        Ok(())
    }
}
