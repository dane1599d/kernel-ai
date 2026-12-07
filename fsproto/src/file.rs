//! Reading and replacing a whole file over `kai-fs 1`, for a client that holds
//! a `Dir` (`updated`'s folders): the open file's handle is closed on every
//! path, the failed ones too. The exchange itself is the client's [`Link`], the
//! kernel's CALL_H in a service and a fake in the host tests.

use crate::{How, Listing, MAX_DATA, MAX_LIST, Reply, Request};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// One `kai-fs 1` exchange and the closing of a handle it gave.
pub trait Link {
    type Handle: Copy + core::fmt::Debug;
    /// `request` on handle `on`: the reply, and the handle it moved.
    fn ask(
        &mut self,
        on: Self::Handle,
        request: &Request,
    ) -> Result<(Reply, Option<Self::Handle>), String>;
    fn close(&mut self, handle: Self::Handle);
}

/// `name` in `dir` opened with `rights` (the bits `Request::Open` carries), or
/// `None` if there is no such file.
pub fn open<L: Link>(
    link: &mut L,
    dir: L::Handle,
    name: &str,
    how: How,
    rights: u32,
) -> Result<Option<L::Handle>, String> {
    let request = Request::Open {
        path: name.into(),
        rights,
        how,
    };
    match link.ask(dir, &request)? {
        (Reply::Opened(..), Some(file)) => Ok(Some(file)),
        (Reply::Failed(crate::Error::NotFound), _) => Ok(None),
        other => Err(format!("opening {name}: {other:?}")),
    }
}

/// The whole of `name` in `dir` (opened with `read`), or `None` if there is no
/// such file.
pub fn read<L: Link>(
    link: &mut L,
    dir: L::Handle,
    name: &str,
    read: u32,
) -> Result<Option<Vec<u8>>, String> {
    let Some(file) = open(link, dir, name, How::Existing, read)? else {
        return Ok(None);
    };
    let result = (|| {
        let mut out = Vec::new();
        loop {
            let request = Request::Read {
                off: out.len() as u64,
                len: MAX_DATA as u32,
            };
            match link.ask(file, &request)? {
                (Reply::Data(bytes), _) if bytes.is_empty() => return Ok(out),
                (Reply::Data(bytes), _) => out.extend_from_slice(&bytes),
                other => return Err(format!("reading {name}: {other:?}")),
            }
        }
    })();
    link.close(file);
    result.map(Some)
}

/// Every name in `dir`, each page asked for after the last until none
/// follows: a folder of more than one listing's [`MAX_LIST`] names is listed
/// whole, never cut at the first page.
pub fn list<L: Link>(link: &mut L, dir: L::Handle) -> Result<Vec<Listing>, String> {
    let mut all = Vec::new();
    let mut after = None;
    loop {
        let request = Request::List {
            after,
            max: MAX_LIST,
        };
        match link.ask(dir, &request)? {
            (Reply::Listed { names, more }, _) => {
                all.extend(names);
                match more {
                    Some(cursor) => after = Some(cursor),
                    None => return Ok(all),
                }
            }
            other => return Err(format!("listing: {other:?}")),
        }
    }
}

/// Replaces `name` in `dir` with `bytes`, in one `fs` action so a reader never
/// sees half of it. `read_write` is the rights it opens the file with.
pub fn write<L: Link>(
    link: &mut L,
    dir: L::Handle,
    name: &str,
    bytes: &[u8],
    read_write: u32,
) -> Result<(), String> {
    fn done<H>(
        name: &str,
        what: &str,
        reply: Result<(Reply, Option<H>), String>,
    ) -> Result<(), String> {
        match reply? {
            (Reply::Done | Reply::Committed { .. }, _) => Ok(()),
            (other, _) => Err(format!("{what} {name}: {other:?}")),
        }
    }
    done(
        name,
        "beginning",
        link.ask(dir, &Request::Begin { action: 0 }),
    )?;
    let result = (|| {
        let file = match open(link, dir, name, How::Existing, read_write)? {
            Some(file) => file,
            None => open(link, dir, name, How::CreateFile, read_write)?
                .ok_or_else(|| format!("no {name}"))?,
        };
        let filled = (|| {
            done(
                name,
                "truncating",
                link.ask(file, &Request::Truncate { size: 0 }),
            )?;
            for (n, chunk) in bytes.chunks(MAX_DATA).enumerate() {
                let request = Request::Write {
                    off: (n * MAX_DATA) as u64,
                    data: chunk.into(),
                };
                match link.ask(file, &request)? {
                    (Reply::Done, _) => {}
                    other => return Err(format!("writing {name}: {other:?}")),
                }
            }
            Ok(())
        })();
        link.close(file);
        filled
    })();
    match result {
        Ok(()) => done(name, "committing", link.ask(dir, &Request::Commit)),
        Err(why) => {
            let _ = link.ask(dir, &Request::Abort);
            Err(why)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Error, Kind, Stat};
    use alloc::collections::BTreeSet;
    use alloc::vec;

    /// A link to a disk that is full: every Write fails, and each handle it
    /// gives is counted until it is closed.
    #[derive(Default)]
    struct Full {
        open: BTreeSet<u32>,
        next: u32,
        /// Reads fail instead of answering.
        read_fails: bool,
    }

    impl Link for Full {
        type Handle = u32;

        fn ask(&mut self, _: u32, request: &Request) -> Result<(Reply, Option<u32>), String> {
            Ok(match request {
                Request::Open { .. } => {
                    self.next += 1;
                    self.open.insert(self.next);
                    let stat = Stat {
                        kind: Kind::File,
                        object: 1,
                        size: 0,
                        mtime: 0,
                        crtime: 0,
                        changed: 0,
                    };
                    (Reply::Opened(stat, 0), Some(self.next))
                }
                Request::Write { .. } => (Reply::Failed(Error::NoSpace), None),
                Request::Read { .. } if self.read_fails => (Reply::Failed(Error::Io), None),
                _ => (Reply::Done, None),
            })
        }

        fn close(&mut self, handle: u32) {
            self.open.remove(&handle);
        }
    }

    #[test]
    fn a_write_that_fails_closes_the_file_it_opened() {
        let mut link = Full::default();
        for _ in 0..100 {
            let result = write(&mut link, 0, "x", &vec![0; 10_000], 3);
            assert!(result.is_err());
        }
        assert!(
            link.open.is_empty(),
            "{} handles still open",
            link.open.len()
        );
    }

    /// A folder of `names`, listed a page of at most `max` names at a time
    /// after the cursor's name.
    struct Folder {
        names: Vec<alloc::string::String>,
    }

    impl Link for Folder {
        type Handle = u32;

        fn ask(&mut self, _: u32, request: &Request) -> Result<(Reply, Option<u32>), String> {
            let Request::List { after, max } = request else {
                return Ok((Reply::Failed(Error::Invalid), None));
            };
            let from = match after {
                Some(cursor) => self.names.iter().position(|n| *n == cursor.name).unwrap() + 1,
                None => 0,
            };
            let page: Vec<Listing> = self.names[from..]
                .iter()
                .take(*max as usize)
                .map(|name| Listing {
                    name: name.clone(),
                    kind: Kind::File,
                    object: 1,
                })
                .collect();
            let more = (from + page.len() < self.names.len()).then(|| crate::Cursor {
                hash: 0,
                name: page.last().unwrap().name.clone(),
            });
            Ok((Reply::Listed { names: page, more }, None))
        }

        fn close(&mut self, _: u32) {}
    }

    #[test]
    fn a_folder_past_one_page_is_listed_whole() {
        for count in [0, 1, 24, 25, 600] {
            let names: Vec<_> = (0..count).map(|n| alloc::format!("m{n:04}-1")).collect();
            let mut link = Folder {
                names: names.clone(),
            };
            let listed: Vec<_> = list(&mut link, 0)
                .unwrap()
                .into_iter()
                .map(|l| l.name)
                .collect();
            assert_eq!(listed, names, "{count} names");
        }
    }

    #[test]
    fn a_read_that_fails_closes_the_file_it_opened() {
        let mut link = Full {
            read_fails: true,
            ..Full::default()
        };
        for _ in 0..100 {
            assert!(read(&mut link, 0, "x", 1).is_err());
        }
        assert!(
            link.open.is_empty(),
            "{} handles still open",
            link.open.len()
        );
    }
}
