//! `/home/user` as the `index` agent's `Dir` sees it, for `searchcore`'s walk:
//! `ChangesSince` paged to the round's end, and each changed object's path
//! now, from a listing of the home folder (kaifs's rows name objects, not
//! paths). An object the listing does not reach (trashed, deleted or moved
//! out) has no path, and leaves the index.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use fsproto::{How, Kind, Reply, Request};
use kabi::handle::{Handle, Rights};
use searchcore::{Changed, Changes, Files};
use semindex::scope::HOME;
use user::kaifs::{ask, read_at};
use user::sys;

/// Most objects one listing walks; past it the listing fails, and is tried again.
const MAX_LISTED: usize = 100_000;
/// Names a List page asks for.
const PAGE: u32 = 128;

pub struct Home {
    pub dir: Handle,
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

    /// Everything under `folder`, any depth, each with its stat and path.
    fn list(&self, folder: &str, out: &mut Vec<Changed>) -> Result<(), String> {
        let rights = Rights::READ | Rights::ENUMERATE;
        let Some((_, held)) = self.open(folder, rights)? else {
            return Err(format!("{folder} is not there"));
        };
        let dir = if folder == HOME { self.dir } else { held.0 };
        let mut after = None;
        loop {
            let request = Request::List { after, max: PAGE };
            let (names, more) = match ask(dir, request)? {
                (Reply::Listed { names, more }, _) => (names, more),
                other => return Err(format!("listing {folder}: {other:?}")),
            };
            for name in names {
                let path = format!("{folder}/{}", name.name);
                let Some((stat, _)) = self.open(&path, rights)? else {
                    continue;
                };
                let is_dir = stat.kind == Kind::Dir;
                out.push(Changed {
                    stat,
                    path: Some(path.clone()),
                });
                if out.len() > MAX_LISTED {
                    return Err(String::from("too many files to list"));
                }
                if is_dir {
                    self.list(&path, out)?;
                }
            }
            match more {
                Some(cursor) => after = Some(cursor),
                None => return Ok(()),
            }
        }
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
            });
        }
        let mut listed = Vec::new();
        self.list(HOME, &mut listed)?;
        let paths: BTreeMap<u64, String> = listed
            .into_iter()
            .filter_map(|c| Some((c.stat.object, c.path?)))
            .collect();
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
        self.list(folder, &mut out)?;
        Ok(out)
    }

    fn present(&mut self, path: &str) -> Result<bool, String> {
        Ok(self.open(path, Rights::READ)?.is_some())
    }
}
