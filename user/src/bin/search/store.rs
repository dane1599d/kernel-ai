//! `kai-index 1` on the `index` volume, through the `dir=index` root: one file,
//! each append and each rewrite in one kaifs action, so all of it lands or
//! none does (ADR 0013 §4). The volume takes no undo snapshot (`kaifs`'s
//! `undo_life`), and only this agent reaches it.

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
/// The most of the index file read back: past it the file is not read, and
/// the index is rebuilt. A quarter of this line's 32 MiB.
const MAX_INDEX: u64 = searchcore::MAX_INDEX as u64;
/// Tries of an action another caller's action keeps Busy.
const BUSY_TRIES: u32 = 100;
const BUSY_MS: u64 = 20;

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
        self.actions += 1;
        let begin = Request::Begin {
            action: self.actions,
        };
        let mut tries = 0;
        loop {
            match ask(self.root, begin.clone())? {
                (Reply::Done, _) => break,
                (Reply::Failed(fsproto::Error::Busy), _) if tries < BUSY_TRIES => {
                    tries += 1;
                    sys::sleep_ms(BUSY_MS);
                }
                other => return Err(format!("beginning an index action: {other:?}")),
            }
        }
        let done = self
            .file(make)
            .and_then(|file| file.ok_or_else(|| String::from("the index file is not there")))
            .and_then(|file| {
                let done = change(file);
                let _ = sys::handle_close(file);
                done
            });
        if let Err(why) = done {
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

    fn replace(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.action(true, |file| {
            truncate(file, 0)?;
            write_at(file, 0, bytes)
        })
    }
}
