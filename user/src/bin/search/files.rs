//! `/home/user` as the `index` agent's `Dir` sees it, for `searchcore`'s walk:
//! `ChangesSince` paged to the round's end, and each changed object's path
//! now, from a listing of the home folder (kaifs's rows name objects, not
//! paths), the home folder's own object included. An object the listing does
//! not reach (trashed, deleted or moved out) has no path, and leaves the index.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use fsproto::{How, Kind, Reply, Request};
use kabi::handle::{Handle, Rights};
use searchcore::{Changed, Changes, Files};
use semindex::scope::{HOME, MAX_PATH};
use user::kaifs::{ask, read_at};
use user::{println, sys};

/// Most objects one listing walks; past it the rest is not listed, so it is not
/// indexed, and each walk says so.
const MAX_LISTED: usize = 100_000;
/// Names a List page asks for.
const PAGE: u32 = 128;

pub struct Home {
    pub dir: Handle,
    /// A listing cut at its limit has been said, until one is not.
    told: bool,
}

impl Home {
    pub fn new(dir: Handle) -> Self {
        Self { dir, told: false }
    }
}

/// Closes `handle` when dropped.
struct Held(Handle);

impl Drop for Held {
    fn drop(&mut self) {
        let _ = sys::handle_close(self.0);
    }
}

/// `path`, absolute under [`HOME`], relative to the home folder's `Dir`.
fn relative(path: &str) -> Option<&str> {
    path.strip_prefix(HOME)?.strip_prefix('/')
}

/// One object a listing reached: its object, kind and absolute path.
struct Listed {
    object: u64,
    kind: Kind,
    path: String,
}

impl Home {
    /// `path` opened with `rights`: its stat and handle, or `None` when it is
    /// not there.
    fn open(&self, path: &str, rights: Rights) -> Result<Option<(fsproto::Stat, Held)>, String> {
        if path == HOME {
            return match ask(self.dir, Request::Stat)? {
                (Reply::Stat(stat), _) => Ok(Some((stat, Held(Handle::NONE)))),
                other => Err(format!("the home folder's stat: {other:?}")),
            };
        }
        let rel = relative(path).ok_or("a path outside the home folder")?;
        let request = Request::Open {
            path: rel.into(),
            rights: rights.bits(),
            how: How::Existing,
        };
        match ask(self.dir, request)? {
            (Reply::Opened(stat, _), Some(handle)) => Ok(Some((stat, Held(handle)))),
            (Reply::Failed(fsproto::Error::NotFound), _) => Ok(None),
            other => Err(format!("opening {path}: {other:?}")),
        }
    }

    /// Everything under `folder`, any depth, from the listings' names: only
    /// folders are opened, one at a time, and none past [`MAX_PATH`] is
    /// descended into. Past [`MAX_LISTED`] the rest is left out, and the
    /// answer says it was cut.
    fn list(&self, folder: &str) -> Result<(Vec<Listed>, bool), String> {
        let rights = Rights::READ | Rights::ENUMERATE;
        let mut out = Vec::new();
        let mut folders = Vec::from([String::from(folder)]);
        while let Some(at) = folders.pop() {
            let Some((_, held)) = self.open(&at, rights)? else {
                // Gone since its folder was listed: nothing under it now.
                if at == folder {
                    return Err(format!("{folder} is not there"));
                }
                continue;
            };
            let dir = if at == HOME { self.dir } else { held.0 };
            let mut after = None;
            loop {
                let request = Request::List { after, max: PAGE };
                let (names, more) = match ask(dir, request)? {
                    (Reply::Listed { names, more }, _) => (names, more),
                    other => return Err(format!("listing {at}: {other:?}")),
                };
                for name in names {
                    if out.len() >= MAX_LISTED {
                        return Ok((out, true));
                    }
                    let path = format!("{at}/{}", name.name);
                    if name.kind == Kind::Dir && path.len() <= MAX_PATH {
                        folders.push(path.clone());
                    }
                    out.push(Listed {
                        object: name.object,
                        kind: name.kind,
                        path,
                    });
                }
                match more {
                    Some(cursor) => after = Some(cursor),
                    None => break,
                }
            }
        }
        Ok((out, false))
    }
}

impl Files for Home {
    fn changes(&mut self, since: u64) -> Result<Changes, String> {
        let mut rows = Vec::new();
        let mut after = None;
        let (generation, fallbacks) = loop {
            match ask(self.dir, Request::ChangesSince { since, after })? {
                (
                    Reply::ChangesPage {
                        rows: page,
                        more,
                        upto,
                        fallbacks,
                    },
                    _,
                ) => {
                    after = page.last().map(|row| (upto, row.object));
                    rows.extend(page);
                    if !more || after.is_none() {
                        break (upto, fallbacks);
                    }
                }
                other => return Err(format!("changes since {since}: {other:?}")),
            }
        };
        if rows.is_empty() {
            return Ok(Changes {
                rows: Vec::new(),
                generation,
                fallbacks,
                truncated: false,
            });
        }
        // The home folder's own object too: a file trashed straight from it
        // changes only the home folder, and the walk learns of it there.
        let (home, _) = self.open(HOME, Rights::READ)?.ok_or("no home folder")?;
        let (listed, truncated) = self.list(HOME)?;
        if truncated && !self.told {
            println!("search: more than {MAX_LISTED} objects; the rest is not indexed");
        }
        self.told = truncated;
        let mut paths: BTreeMap<u64, String> = listed
            .into_iter()
            .map(|listed| (listed.object, listed.path))
            .collect();
        paths.insert(home.object, String::from(HOME));
        let rows = rows
            .into_iter()
            .map(|stat| Changed {
                path: paths.get(&stat.object).cloned(),
                stat,
            })
            .collect();
        Ok(Changes {
            rows,
            generation,
            fallbacks,
            truncated,
        })
    }

    fn read(&mut self, path: &str, max: u64) -> Result<Vec<u8>, String> {
        let (stat, file) = self
            .open(path, Rights::READ)?
            .ok_or_else(|| format!("{path} is not there"))?;
        if stat.size > max {
            return Err(format!("{path} is larger than {max} bytes"));
        }
        let mut bytes = alloc::vec![0; stat.size as usize];
        let len = read_at(file.0, 0, &mut bytes)?;
        bytes.truncate(len);
        Ok(bytes)
    }

    fn files_under(&mut self, folder: &str) -> Result<Vec<Changed>, String> {
        let mut out = Vec::new();
        for listed in self.list(folder)?.0 {
            // A file's stat is what the walk compares with the entry indexed.
            let stat = match listed.kind {
                // A folder's row is used for its object and path alone.
                Kind::Dir => fsproto::Stat {
                    kind: Kind::Dir,
                    object: listed.object,
                    size: 0,
                    mtime: 0,
                    crtime: 0,
                    changed: 0,
                },
                _ => match self.open(&listed.path, Rights::READ)? {
                    Some((stat, _)) => stat,
                    None => continue,
                },
            };
            out.push(Changed {
                stat,
                path: Some(listed.path),
            });
        }
        Ok(out)
    }

    fn present(&mut self, path: &str) -> Result<bool, String> {
        Ok(self.open(path, Rights::READ)?.is_some())
    }
}
