//! `kai-index 1` on the `index` volume, through the `dir=index` root: one file,
//! each append and each rewrite in one kaifs action, so all of it lands or
//! none does (ADR 0013 §4). The volume takes no undo snapshot (`kaifs`'s
//! `undo_life`), and only this agent reaches it.
//!
//! A rewrite of the index (up to [`MAX_INDEX`]) is not written inside an
//! action: that would keep every other caller `Busy` for as long as `fs`
//! takes to write it, which on a slow boot can pass their 2 s backstop. It is
//! written into a scratch file first, each write its own commit, and the
//! action only swaps the names: one of [`SCRATCH`] takes the index's name and
//! the index takes the other's, so there is always one scratch file holding
//! the old index and one name free, and a crash before the action leaves the
//! index as it was.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use fsproto::{How, Reply, Request};
use kabi::handle::{Handle, Rights};
use searchcore::Store;
use user::kaifs::{ask, open, read_at, write_at};
use user::{println, sys};

/// The index file's name in the volume's root.
pub const FILE: &str = "kai-index";
/// The two names a rewrite of the index is written under: at rest one of them
/// holds the index before the last rewrite (or neither exists yet), and the
/// other is free.
const SCRATCH: [&str; 2] = ["kai-index.a", "kai-index.b"];
/// The most of the index file read back: past it the file is not read, and
/// the index is rebuilt. A quarter of this line's 32 MiB.
const MAX_INDEX: u64 = searchcore::MAX_INDEX as u64;

pub struct Volume {
    pub root: Handle,
    /// The file in the root this volume keeps.
    name: &'static str,
    /// The most of it read back.
    cap: u64,
    /// Action numbers, this process's own.
    actions: u64,
}

impl Volume {
    pub fn new(root: Handle) -> Self {
        Self {
            root,
            name: FILE,
            cap: MAX_INDEX,
            actions: 0,
        }
    }

    /// The embedder's pin file in the same root ([`semindex::pinfile`]), kept
    /// the way the index is: each write one kaifs action.
    pub fn pin(root: Handle) -> Self {
        Self {
            root,
            name: semindex::pinfile::FILE,
            cap: semindex::pinfile::MAX_LEN as u64,
            actions: 0,
        }
    }

    /// The index file, made first when `make` and it is not there.
    fn file(&self, make: bool) -> Result<Option<Handle>, String> {
        let rights = Rights::READ | Rights::WRITE;
        match open(self.root, self.name, How::Existing, rights)? {
            None if make => open(self.root, self.name, How::CreateFile, rights),
            found => Ok(found),
        }
    }

    /// Runs `change` on the index file in one action: committed whole, or
    /// aborted.
    fn action(
        &mut self,
        make: bool,
        change: impl FnOnce(Handle) -> Result<(), String>,
    ) -> Result<(), String> {
        self.in_action(|volume| {
            let file = volume
                .file(make)?
                .ok_or_else(|| String::from("the index file is not there"))?;
            let done = change(file);
            let _ = sys::handle_close(file);
            done
        })
    }

    /// Runs `change` in one action on the root, aborting it if it fails.
    fn in_action(
        &mut self,
        change: impl FnOnce(&Self) -> Result<(), String>,
    ) -> Result<(), String> {
        self.actions += 1;
        let begin = Request::Begin {
            action: self.actions,
        };
        // `ask` waits out another caller's action (`user::kaifs::unbusy`).
        match ask(self.root, begin)? {
            (Reply::Done, _) => {}
            other => return Err(format!("beginning an index action: {other:?}")),
        }
        if let Err(why) = change(self) {
            let _ = ask(self.root, Request::Abort);
            return Err(why);
        }
        // Any answer but Committed, no answer included, leaves the action
        // to abort: an open one would keep other writers Busy.
        match ask(self.root, Request::Commit) {
            Ok((Reply::Committed { .. }, _)) => Ok(()),
            other => {
                let _ = ask(self.root, Request::Abort);
                Err(format!("committing the index: {other:?}"))
            }
        }
    }

    /// Writes `bytes` as the index file, whole, without holding an action open
    /// while they are written. `false` when there is no index file yet to swap
    /// the new one for.
    fn swap(&mut self, bytes: &[u8]) -> Result<bool, String> {
        let Some(live) = self.file(false)? else {
            return Ok(false);
        };
        let _ = sys::handle_close(live);
        let [a, b] = SCRATCH;
        let rights = Rights::READ | Rights::WRITE;
        let (scratch, free) = match open(self.root, a, How::Existing, rights)? {
            Some(file) => (file, b),
            None => match open(self.root, b, How::Existing, rights)? {
                Some(file) => (file, a),
                None => (
                    open(self.root, a, How::CreateFile, rights)?.ok_or("no scratch")?,
                    b,
                ),
            },
        };
        let scratch_name = if free == b { a } else { b };
        let written = truncate(scratch, 0).and_then(|()| write_at(scratch, 0, bytes));
        let _ = sys::handle_close(scratch);
        written?;
        // Inside the action only the names change.
        self.in_action(|volume| {
            rename(volume.root, volume.name, free)?;
            rename(volume.root, scratch_name, volume.name)
        })?;
        Ok(true)
    }
}

/// `from` renamed to `to` in the root's folder.
fn rename(root: Handle, from: &str, to: &str) -> Result<(), String> {
    let request = Request::Rename {
        from: String::from(from),
        to: String::from(to),
    };
    match ask(root, request)? {
        (Reply::Done, _) => Ok(()),
        other => Err(format!("renaming {from} to {to}: {other:?}")),
    }
}

/// The file's size.
fn size(file: Handle) -> Result<u64, String> {
    match ask(file, Request::Stat)? {
        (Reply::Stat(stat), _) => Ok(stat.size),
        other => Err(format!("the index file's stat: {other:?}")),
    }
}

fn truncate(file: Handle, len: u64) -> Result<(), String> {
    match ask(file, Request::Truncate { size: len })? {
        (Reply::Done, _) => Ok(()),
        other => Err(format!("cutting the index file: {other:?}")),
    }
}

impl Store for Volume {
    fn load(&mut self) -> Result<Vec<u8>, String> {
        let Some(file) = self.file(false)? else {
            return Ok(Vec::new());
        };
        let read = size(file).and_then(|len| {
            if len > self.cap {
                let then = if self.name == FILE {
                    "rebuilt"
                } else {
                    "ignored"
                };
                println!(
                    "search: {} is {len} bytes, over {}; {then}",
                    self.name, self.cap
                );
                return Ok(Vec::new());
            }
            let mut bytes = alloc::vec![0; len as usize];
            let got = read_at(file, 0, &mut bytes)?;
            bytes.truncate(got);
            Ok(bytes)
        });
        let _ = sys::handle_close(file);
        read
    }

    fn truncate(&mut self, len: usize) -> Result<(), String> {
        self.action(false, |file| truncate(file, len as u64))
    }

    fn append(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.action(false, |file| write_at(file, size(file)?, bytes))
    }

    fn gap(&mut self) {
        sys::sleep_ms(fsproto::busy::WAIT_MS);
    }

    fn replace(&mut self, bytes: &[u8]) -> Result<(), String> {
        // The index is written beside itself and swapped in; the pin file, a
        // few bytes, and a first index file, are written in one action.
        if self.name == FILE {
            match self.swap(bytes) {
                Ok(true) => return Ok(()),
                Ok(false) => {}
                Err(why) => println!(
                    "search: writing the index beside itself failed ({why}); written whole"
                ),
            }
        }
        self.action(true, |file| {
            truncate(file, 0)?;
            write_at(file, 0, bytes)
        })
    }
}
