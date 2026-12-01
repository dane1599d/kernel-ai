//! The `memory` volume (ADR 0013 §3, M2): the person's memories, one file
//! `m<id>` each in its root, which the shell alone reaches.
//!
//! The root is asked for with [`Request::MemoryRoot`] on the `/system/state`
//! `Dir` and kept here, private: no route, script, app or agent is ever handed
//! it or a handle beneath it, and no file row resolves through it (those go
//! through `Files`' home `Dir` only). Each change, however many files it
//! writes, trashes or brings back, is one action of its own, or part of the
//! line's open one, as `/system/state`'s files are: all of it lands or none.

use super::{ask, close, expect_done, list, open, read_all, unexpected, write_all};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::Cell;
use fsproto::{How, Reply, Request, TrashItem};
use kabi::handle::{Handle, Rights};
use shellcore::{MemoryOp, MemoryTrashed};
use user::sys;

/// The `memory` volume's root, asked for once on `/system/state`.
pub struct MemoryVol {
    state: Option<Handle>,
    root: Cell<Option<Handle>>,
}

impl MemoryVol {
    /// The volume reached through `state`, the `/system/state` `Dir`.
    pub(super) fn new(state: Option<Handle>) -> Self {
        Self {
            state,
            root: Cell::new(None),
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

    /// Every file in the root, with its text; folders (the trash's own) are
    /// not memories and are passed over.
    pub fn files(&self) -> Result<Vec<(String, String)>, String> {
        let root = self.root()?;
        let mut files = Vec::new();
        for name in list(root)? {
            if name.ends_with('/') {
                continue;
            }
            let file = open(root, &name, How::Existing, Rights::READ)?;
            let text = read_all(file);
            close(file);
            files.push((name, text?));
        }
        Ok(files)
    }

    /// Runs `ops` in order as one action (the line's open one if `action`
    /// is `None`, else action `action` of its own): all of them or none. The
    /// trash id of each Trash, in order.
    ///
    /// `TrashRestore` brings back the newest item trashed at a path, so a
    /// Restore of one that is not the newest there, before or after this
    /// change's own Trashes, is refused before anything is asked, never
    /// mistaken for it.
    pub fn change(&self, ops: &[MemoryOp<'_>], action: Option<u64>) -> Result<Vec<u64>, String> {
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
                    MemoryOp::Trash(name) => {
                        expect_done(root, Request::Trash { name: name.into() })?;
                    }
                    MemoryOp::Restore(_) => {
                        let path = restores.next().cloned().unwrap_or_default();
                        expect_done(root, Request::TrashRestore { path })?;
                    }
                }
            }
            Ok(())
        })?;
        // The newest item that was each trashed name is the one just trashed.
        let items = self.items()?;
        ops.iter()
            .filter_map(|op| match *op {
                MemoryOp::Trash(name) => Some(name),
                _ => None,
            })
            .map(|name| {
                items
                    .iter()
                    .rev()
                    .find(|item| item.path == name)
                    .map(|item| item.id)
                    .ok_or_else(|| format!("{name} is not in the trash after it was trashed"))
            })
            .collect()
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

    /// The trash, oldest first, with each item's age.
    pub fn trash_list(&self) -> Result<Vec<MemoryTrashed>, String> {
        let now = sys::clock_now()
            .map(|s| s.saturating_mul(1_000_000_000))
            .unwrap_or_else(|_| sys::time_ns());
        Ok(self
            .items()?
            .into_iter()
            .filter(|item| item.kind == fsproto::Kind::File)
            .map(|item| MemoryTrashed {
                trash: item.id,
                name: item.path,
                age_ns: now.saturating_sub(item.deleted),
            })
            .collect())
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

    /// Runs `change` in the open action (`action` `None`), or in action
    /// `action` of its own on the root, committed, or aborted if it failed.
    fn changed(
        &self,
        root: Handle,
        action: Option<u64>,
        change: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let Some(action) = action else {
            return change();
        };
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
