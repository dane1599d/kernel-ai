//! The `memory` volume (ADR 0013 §3, M2): the person's memories, one file
//! `m<id>-<v>` per version of each in its root, and the high-water file,
//! which the shell alone reaches.
//!
//! The root is asked for with [`Request::MemoryRoot`] on the `/system/state`
//! `Dir` and kept here, private: no route, script, app or agent is ever handed
//! it or a handle beneath it, and no file row resolves through it (those go
//! through `Files`' home `Dir` only). Each change, however many files it
//! writes, trashes or brings back, is one action of its own: all of it lands
//! or none.

use super::{ask, close, expect_done, open, read_all, unexpected, write_all};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::Cell;
use fsproto::{How, Reply, Request, TrashItem};
use kabi::handle::{Handle, Rights};
use shellcore::{HIGH_WATER, MemoryOp, MemoryTrashed};
use user::sys;

/// How long a reading of `fs`'s clock is used before it is read again.
const CLOCK_EVERY_NS: u64 = 60 * 1_000_000_000;

/// The `memory` volume's root, asked for once on `/system/state`.
pub struct MemoryVol {
    state: Option<Handle>,
    root: Cell<Option<Handle>>,
    /// `fs`'s clock as last read, and when (the shell's uptime) it was.
    clock: Cell<Option<(u64, u64)>>,
}

impl MemoryVol {
    /// The volume reached through `state`, the `/system/state` `Dir`.
    pub(super) fn new(state: Option<Handle>) -> Self {
        Self {
            state,
            root: Cell::new(None),
            clock: Cell::new(None),
        }
    }

    /// The root, asked for on first use. Never handed out.
    fn root(&self) -> Result<Handle, String> {
        if let Some(root) = self.root.get() {
            return Ok(root);
        }
        let state = self
            .state
            .ok_or_else(|| String::from("this shell has no memory volume"))?;
        match ask(state, Request::MemoryRoot)? {
            (Reply::Opened(..), Some(root)) => {
                self.root.set(Some(root));
                Ok(root)
            }
            (other, _) => Err(format!("the memory volume: {}", unexpected(&other))),
        }
    }

    /// Every file in the root, with its text, the listing paged to its end
    /// (512 memories and their versions are past one listing's 200); folders
    /// (the trash's own) are passed over.
    pub fn files(&self) -> Result<Vec<(String, String)>, String> {
        let root = self.root()?;
        let mut files = Vec::new();
        let mut after = None;
        loop {
            let request = Request::List {
                after,
                max: fsproto::MAX_LIST,
            };
            let (page, more) = match ask(root, request)?.0 {
                Reply::Listed { names, more } => (names, more),
                other => return Err(unexpected(&other)),
            };
            for listed in page {
                if listed.kind != fsproto::Kind::File {
                    continue;
                }
                let file = open(root, &listed.name, How::Existing, Rights::READ)?;
                let text = read_all(file);
                close(file);
                files.push((listed.name, text?));
            }
            match more {
                Some(cursor) => after = Some(cursor),
                None => return Ok(files),
            }
        }
    }

    /// Runs `ops` in order as action `action`, of its own: all of them or
    /// none. Each restored file's text goes to `check` before the commit, and
    /// one it refuses aborts the whole. Once committed, the trash id of each
    /// Trash, in order, `None` for one the trash could not then be read for.
    ///
    /// `TrashRestore` brings back the newest item trashed at a path, so a
    /// Restore of one that is not the newest there, before or after this
    /// change's own Trashes, is refused before anything is asked, never
    /// mistaken for it.
    pub fn change(
        &self,
        ops: &[MemoryOp<'_>],
        check: &mut dyn FnMut(&str) -> Result<(), String>,
        action: u64,
    ) -> Result<Vec<Option<u64>>, String> {
        let root = self.root()?;
        let items = self.items()?;
        let mut restores = Vec::new();
        for op in ops {
            let MemoryOp::Restore(trash) = *op else {
                continue;
            };
            let path = items
                .iter()
                .find(|item| item.id == trash)
                .map(|item| item.path.clone())
                .ok_or_else(|| String::from("that memory is no longer in the trash"))?;
            let newest = items.iter().rev().find(|item| item.path == path);
            let trashed_here = ops.iter().any(|o| *o == MemoryOp::Trash(&path));
            if newest.map(|item| item.id) != Some(trash) || trashed_here {
                return Err(format!(
                    "a later {path} is in the trash, so this one cannot be brought back"
                ));
            }
            restores.push(path);
        }
        self.changed(root, action, || {
            let mut restores = restores.iter();
            for op in ops {
                match *op {
                    MemoryOp::Write { name, text } => {
                        let file = open(root, name, How::CreateFile, Rights::WRITE)?;
                        let wrote = write_all(file, text.as_bytes());
                        close(file);
                        wrote?;
                    }
                    MemoryOp::Put { name, text } => put(root, name, text)?,
                    MemoryOp::Trash(name) => {
                        expect_done(root, Request::Trash { name: name.into() })?;
                    }
                    MemoryOp::Restore(_) => {
                        let path = restores.next().cloned().unwrap_or_default();
                        expect_done(root, Request::TrashRestore { path: path.clone() })?;
                        let file = open(root, &path, How::Existing, Rights::READ)?;
                        let text = read_all(file);
                        close(file);
                        check(&text?)?;
                    }
                }
            }
            Ok(())
        })?;
        // Committed: a trash that cannot be read now leaves the change made.
        let items = self.items().unwrap_or_default();
        Ok(ops
            .iter()
            .filter_map(|op| match *op {
                MemoryOp::Trash(name) => Some(name),
                _ => None,
            })
            .map(|name| {
                // The newest item that was the name is the one just trashed.
                items
                    .iter()
                    .rev()
                    .find(|item| item.path == name)
                    .map(|item| item.id)
            })
            .collect())
    }

    /// Removes trash item `trash` for good, with every snapshot of the volume
    /// that holds it (`TrashDrop`), committed on its own: never inside an
    /// action, which `fs` refuses.
    pub fn drop_item(&self, trash: u64) -> Result<(), String> {
        let root = self.root()?;
        match ask(root, Request::TrashDrop { id: trash })?.0 {
            Reply::Emptied { .. } => Ok(()),
            other => Err(unexpected(&other)),
        }
    }

    /// The trash, oldest first, with each item's age on `fs`'s clock alone
    /// (r204 item 7): its `deleted` against [`MemoryVol::fs_now`]. `action`
    /// is the action a reading of the clock may take.
    pub fn trash_list(&self, action: Option<u64>) -> Result<Vec<MemoryTrashed>, String> {
        let items = self.items()?;
        let latest = items.iter().map(|item| item.deleted).max().unwrap_or(0);
        let now = match items.is_empty() {
            true => 0,
            false => self.fs_now(action).unwrap_or(0).max(latest),
        };
        Ok(items
            .into_iter()
            .filter(|item| item.kind == fsproto::Kind::File)
            .map(|item| MemoryTrashed {
                trash: item.id,
                name: item.path,
                age_ns: now.saturating_sub(item.deleted),
            })
            .collect())
    }

    /// `fs`'s clock, which `TrashItem::deleted` is on: until `kai-fs` tells
    /// it, the time `fs` stamps on [`HIGH_WATER`] when the shell writes it
    /// again with its own bytes, at most once a minute (a reading is used
    /// that long, so an age is at most a minute short, never long). `None`
    /// with no high-water file, or no `action` to write it in.
    fn fs_now(&self, action: Option<u64>) -> Option<u64> {
        let uptime = sys::time_ns();
        if let Some((now, at)) = self.clock.get()
            && uptime.saturating_sub(at) < CLOCK_EVERY_NS
        {
            return Some(now);
        }
        let root = self.root().ok()?;
        let file = open(root, HIGH_WATER, How::Existing, Rights::READ).ok()?;
        let text = read_all(file);
        close(file);
        let text = text.ok()?;
        self.changed(root, action?, || put(root, HIGH_WATER, &text))
            .ok()?;
        let request = Request::Open {
            path: HIGH_WATER.into(),
            rights: Rights::READ.bits(),
            how: How::Existing,
        };
        let now = match ask(root, request).ok()? {
            (Reply::Opened(stat, _), Some(file)) => {
                close(file);
                stat.mtime
            }
            _ => return None,
        };
        self.clock.set(Some((now, uptime)));
        Some(now)
    }

    /// Every item in the root's trash, oldest first, path without its `/`.
    fn items(&self) -> Result<Vec<TrashItem>, String> {
        let root = self.root()?;
        let mut items: Vec<TrashItem> = Vec::new();
        let mut after = None;
        loop {
            match ask(root, Request::TrashList { after })?.0 {
                Reply::Trash { items: page, more } => {
                    after = page.last().map(|item| item.id);
                    items.extend(page.into_iter().map(|mut item| {
                        item.path = String::from(item.path.trim_start_matches('/'));
                        item
                    }));
                    if !more || after.is_none() {
                        return Ok(items);
                    }
                }
                other => return Err(unexpected(&other)),
            }
        }
    }

    /// Runs `change` in action `action` of its own on the root, committed, or
    /// aborted if it failed.
    fn changed(
        &self,
        root: Handle,
        action: u64,
        change: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        if let Err(why) = expect_done(root, Request::Begin { action }) {
            let _ = ask(root, Request::Abort);
            return Err(why);
        }
        let why = match change() {
            Ok(()) => match ask(root, Request::Commit) {
                Ok((Reply::Committed { .. }, _)) => return Ok(()),
                Ok((other, _)) => unexpected(&other),
                Err(why) => why,
            },
            Err(why) => why,
        };
        let _ = ask(root, Request::Abort);
        Err(why)
    }
}

/// Makes file `name` beneath `root` hold `text` whole, made if it is new.
fn put(root: Handle, name: &str, text: &str) -> Result<(), String> {
    let file = open(root, name, How::Existing, Rights::WRITE)
        .or_else(|_| open(root, name, How::CreateFile, Rights::WRITE))?;
    let wrote = expect_done(file, Request::Truncate { size: 0 })
        .and_then(|()| write_all(file, text.as_bytes()));
    close(file);
    wrote
}
