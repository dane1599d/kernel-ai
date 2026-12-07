//! ADR 0013's `memory` volume through `fs` (§3): the user's approved memories,
//! the shell's alone.
//!
//! - The authority is a capability: [`Request::MemoryRoot`] is answered only
//!   on the `/system/state` `Dir` ([`SYSTEM_STATE`]), the one the `state`
//!   capability gives, which only the shell's plan lines hold. On any other
//!   handle it is refused, whoever sends it. As a second check, never the only
//!   one, the caller's process name must be the shell's.
//! - The root it mints is an ordinary `Dir` in the `memory` volume: a path
//!   beneath it never climbs above it ([`Server::walk`]), and kaifs keeps each
//!   volume's tree apart, so it reaches no other volume and not
//!   `/system/state`.
//! - Every call on a handle in the volume, the root or one opened beneath it,
//!   is also served only to the shell by name, so a memory handle an agent, an
//!   app or another service came to hold finds nothing ([`Error::NotFound`],
//!   as for a volume with no badge). The `index` volume is reached only
//!   through `INDEX_ROOT`, which only the (`index`, `search`) line's
//!   `dir=index` grants.
//! - [`Request::Purge`] runs [`kaifs::Fs::purge`], which drops every snapshot
//!   of the volume still holding a forgotten record, so forgetting forgets once
//!   the record's 10-minute undo has passed. It is taken only on a handle in
//!   this volume, with DELETE, outside any action, and commits.
//! - [`Request::TrashDrop`] is how a forgotten record goes for good once its
//!   undo has passed: forgetting is a trash, whose restore is the undo, and
//!   this removes that one item from the trash and purges it in one commit,
//!   leaving every other forgotten record's undo as it was.

use crate::{BASE, Call, DIR_RIGHTS, Mint, Server, Target, error, stat};
#[cfg(doc)]
use fsproto::Request;
use fsproto::{Error, Reply};
use kabi::fs::{Badge, MEMORY, SYSTEM_STATE};
use kaifs::{BlockDev, ROOT};

/// The process name `fs` serves the `memory` volume to: the shell's.
pub const SHELL: &[u8] = b"shell";

impl<D: BlockDev> Server<D> {
    /// Whether `caller`'s process name is the shell's.
    fn is_shell(&self, caller: u64) -> bool {
        let mut name = [0; kabi::MAX_NAME];
        (self.name_of)(caller, &mut name).is_some_and(|len| name.get(..len) == Some(SHELL))
    }

    /// [`Error::NotFound`] for a call on a handle in the `memory` volume from
    /// any caller but the shell, whatever the handle's rights: no app, agent
    /// or other service reaches the user's memories, nor learns they are
    /// there. Calls on other volumes pass.
    pub(crate) fn memory_caller(&self, call: &Call) -> Result<(), Error> {
        match Badge::parse(call.badge).volume != MEMORY || self.is_shell(call.caller) {
            true => Ok(()),
            false => Err(Error::NotFound),
        }
    }

    /// [`Request::MemoryRoot`]: the volume's root, minted with the rights of
    /// the `/system/state` handle it was asked on, as an Open mints a `Dir`:
    /// `(rights & DIR_RIGHTS) | BASE`.
    pub(crate) fn memory_root(&mut self, call: &Call) -> Result<(Reply, Option<Mint>), Error> {
        if call.badge != SYSTEM_STATE || !self.is_shell(call.caller) {
            return Err(Error::Permission);
        }
        let fs = self.fs();
        fs.set_volume(MEMORY.into()).map_err(error)?;
        let inode = fs.stat(ROOT).map_err(error)?;
        let badge = self.badge(MEMORY, false, ROOT)?;
        let mint = Mint {
            file: false,
            rights: (call.rights & DIR_RIGHTS) | BASE,
            badge,
        };
        Ok((Reply::Opened(stat(ROOT, &inode), badge), Some(mint)))
    }

    /// [`Request::Purge`]: the snapshots of `memory` that hold `object`
    /// dropped, how many in [`Reply::Emptied`]. The caller's answer commits
    /// it, as for any change outside an action.
    ///
    /// Only an object gone from the live tree, a record forgotten for good, is
    /// purged: the root, or any object still there (a record kept, or one in
    /// the trash), is Invalid, since every snapshot holds the root and a live
    /// record's snapshots are other records' open undo windows too.
    pub(crate) fn purge(&mut self, call: &Call, object: u64) -> Result<Reply, Error> {
        self.purge_allowed(call)?;
        // The root is always live, so the check below refuses it too: named
        // here so it never depends on that.
        if object == ROOT {
            return Err(Error::Invalid);
        }
        let fs = self.fs();
        fs.set_volume(MEMORY.into()).map_err(error)?;
        match fs.stat(object) {
            Ok(_) => return Err(Error::Invalid),
            Err(kaifs::Error::NotFound) => {}
            Err(e) => return Err(error(e)),
        }
        let count = fs.purge(object).map_err(error)?;
        Ok(Reply::Emptied {
            count: count as u64,
        })
    }

    /// Purge's and TrashDrop's gate: a handle in `memory` with DELETE, outside
    /// any action. Another caller's action is answered Busy before any
    /// request reaches here (`Server::answer`); the caller's own is refused.
    fn purge_allowed(&self, call: &Call) -> Result<(), Error> {
        let delete = call.rights.contains(kabi::handle::Rights::DELETE);
        if Badge::parse(call.badge).volume != MEMORY || !delete {
            return Err(Error::Permission);
        }
        match self.owner {
            Some(_) => Err(Error::Invalid),
            None => Ok(()),
        }
    }

    /// [`Request::TrashDrop`]: trashed file `id` from beneath `target`'s `Dir`
    /// removed for good, then the snapshots of `memory` holding its object
    /// dropped, how many in [`Reply::Emptied`]. A trashed folder is Invalid. One commit, made by the
    /// caller's answer; a failure drops both.
    pub(crate) fn trash_drop(
        &mut self,
        call: &Call,
        target: &Target,
        id: u64,
    ) -> Result<Reply, Error> {
        self.purge_allowed(call)?;
        if target.file {
            return Err(Error::NotDir);
        }
        let (item, _) = self
            .beneath(target.object)?
            .into_iter()
            .find(|(item, _)| item.folder == id)
            .ok_or(Error::NotFound)?;
        // A record is one file; purge takes only the item's own object, so a
        // folder, whose contents other snapshots may hold, is refused.
        if self.fs().stat(item.ino).map_err(error)?.kind != kaifs::FileType::File {
            return Err(Error::Invalid);
        }
        self.drop_slot(item.folder, true)?;
        let count = self.fs().purge(item.ino).map_err(error)?;
        Ok(Reply::Emptied {
            count: count as u64,
        })
    }
}
