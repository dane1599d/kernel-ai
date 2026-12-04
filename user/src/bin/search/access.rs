//! The caller's own `Dir` for a query (S3c; condition 5 of the S3 design): it
//! comes moved with the request, and only what it reaches is searched or sent.
//!
//! - **Its root.** The `Dir`'s object, from `Stat` through it, is looked for
//!   among the home folder's: the home folder itself, or a folder a listing of
//!   it reaches. A `Dir` that is not one, has no READ, or is rooted anywhere
//!   else finds nothing, and the reply says so: search fails closed.
//! - **Ranked.** Only files under that root ([`searchcore::access::Rooted`]).
//! - **Checked.** Object ids are per volume, so a root found by its object is
//!   not proof alone. Each hit is opened through the caller's own `Dir` at its
//!   path there, and kept only when that is the same file the home folder
//!   holds at the hit's path ([`searchcore::access::recheck`]).
//!
//! The `Dir` is the caller's: search only stats, lists and opens through it,
//! READ alone, and closes it once the query is answered.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use fsproto::{How, Kind, Reply, Request};
use kabi::handle::{Handle, Kind as HandleKind, Rights};
use searchcore::access::{Rooted, recheck};
use semindex::scope::{HOME, MAX_PATH};
use user::kaifs::ask;
use user::sys;

/// Most folders a root is looked for among; past it, the `Dir` finds nothing.
const MAX_FOLDERS: usize = 20_000;
/// Names a List page asks for.
const PAGE: u32 = 128;

/// Closes `handle` when dropped.
pub struct Held(pub Handle);

impl Drop for Held {
    fn drop(&mut self) {
        if self.0 != Handle::NONE {
            let _ = sys::handle_close(self.0);
        }
    }
}

/// A caller's `Dir` and the folder under [`HOME`] it is rooted at.
pub struct Caller {
    dir: Held,
    pub rooted: Rooted,
}

/// What a `Dir` handle answers to `Stat`: its object, if it is a folder.
fn folder_object(dir: Handle) -> Result<u64, String> {
    match ask(dir, Request::Stat)? {
        (Reply::Stat(stat), _) if stat.kind == Kind::Dir => Ok(stat.object),
        (Reply::Stat(_), _) => Err(String::from("the folder that came is a file")),
        other => Err(format!("the folder that came: {other:?}")),
    }
}

/// `path` under `on` opened READ: its stat, closed again.
fn stat_at(on: Handle, path: &str) -> Option<fsproto::Stat> {
    let request = Request::Open {
        path: path.into(),
        rights: Rights::READ.bits(),
        how: How::Existing,
    };
    match ask(on, request) {
        Ok((Reply::Opened(stat, _), handle)) => {
            drop(handle.map(Held));
            Some(stat)
        }
        Ok((_, handle)) => {
            drop(handle.map(Held));
            None
        }
        Err(_) => None,
    }
}

/// The folder under [`HOME`] whose object is `object`, from listings of the
/// home folder `home`, breadth first; `None` past [`MAX_FOLDERS`].
fn folder_of(home: Handle, object: u64) -> Result<Option<String>, String> {
    let mut queue: Vec<String> = Vec::from([String::from(HOME)]);
    let mut seen = 0;
    while let Some(at) = queue.pop() {
        seen += 1;
        if seen > MAX_FOLDERS {
            return Ok(None);
        }
        let opened = match at.strip_prefix(HOME).and_then(|r| r.strip_prefix('/')) {
            None => None,
            Some(rel) => {
                let request = Request::Open {
                    path: rel.into(),
                    rights: (Rights::READ | Rights::ENUMERATE).bits(),
                    how: How::Existing,
                };
                match ask(home, request)? {
                    (Reply::Opened(..), Some(handle)) => Some(Held(handle)),
                    // Gone since it was listed: nothing under it now.
                    _ => continue,
                }
            }
        };
        let dir = opened.as_ref().map_or(home, |held| held.0);
        let mut after = None;
        loop {
            let (names, more) = match ask(dir, Request::List { after, max: PAGE })? {
                (Reply::Listed { names, more }, _) => (names, more),
                other => return Err(format!("listing {at}: {other:?}")),
            };
            for name in names.into_iter().filter(|n| n.kind == Kind::Dir) {
                let path = format!("{at}/{}", name.name);
                if name.object == object {
                    return Ok(Some(path));
                }
                if path.len() <= MAX_PATH {
                    queue.insert(0, path);
                }
            }
            match more {
                Some(cursor) => after = Some(cursor),
                None => break,
            }
        }
    }
    Ok(None)
}

impl Caller {
    /// The `Dir` a request moved, among `moved`: exactly one handle, a `Dir`
    /// with READ, rooted at a folder under the home folder `home`. Every handle
    /// that came is closed when what this gives back is dropped.
    pub fn from(moved: &[Handle], home: Handle) -> Result<Caller, String> {
        let mut held: Vec<Held> = moved.iter().map(|&h| Held(h)).collect();
        if held.len() != 1 {
            return Err(String::from("a query needs the caller's one Dir with it"));
        }
        let dir = held.remove(0);
        let info = sys::handle_info(dir.0).map_err(|e| format!("the Dir that came: {e:?}"))?;
        if info.kind() != Some(HandleKind::Dir) || !info.rights().contains(Rights::READ) {
            return Err(String::from(
                "what came with the query is not a Dir that reads",
            ));
        }
        let object = folder_object(dir.0)?;
        let root = match folder_object(home)? == object {
            true => Some(String::from(HOME)),
            false => folder_of(home, object)?,
        };
        let rooted = root
            .as_deref()
            .and_then(Rooted::new)
            .ok_or("the Dir that came is not a folder search indexes")?;
        Ok(Caller { dir, rooted })
    }

    /// `reply` with each hit the caller's `Dir` does not reach as the file the
    /// home folder `home` holds at its path taken out.
    pub fn checked(&self, reply: &str, home: Handle) -> String {
        recheck(reply, |path| {
            let (Some(theirs), Some(ours)) = (
                self.rooted.relative(path),
                path.strip_prefix(HOME).and_then(|r| r.strip_prefix('/')),
            ) else {
                return false;
            };
            match (stat_at(self.dir.0, theirs), stat_at(home, ours)) {
                (Some(a), Some(b)) => a.kind == Kind::File && a.object == b.object,
                _ => false,
            }
        })
    }
}
