//! The requests that take a `Dir` of this server's moved in with them, read
//! by its badge (ENDPOINT_BADGE, [`Server::call_into`]): a Rename's
//! destination, and [`Request::Within`], which says where the moved one is.

use super::*;

/// The longest path [`Request::Within`] answers: `semindex`'s and `kai-fs 1`'s
/// paths stay under it, and a deeper folder is Invalid, never cut short.
const MAX_WITHIN: usize = 1024;

impl<D: BlockDev> Server<D> {
    /// The folder a Rename on `source` moves into: the `Dir` whose badge and
    /// rights the request moved in. It needs CREATE, must be a folder this
    /// server serves in the same volume (kaifs renames within one), and is
    /// never a read-only folder or the apps root, whose openings are held to
    /// one folder a caller ([`Server::own_folder_only`]).
    pub(super) fn rename_into(
        &mut self,
        source: u64,
        badge: u64,
        rights: Rights,
    ) -> Result<u64, Error> {
        if !rights.contains(Rights::CREATE) || read_only(badge) || badge == SYSTEM_APPS {
            return Err(Error::Permission);
        }
        if Badge::parse(badge).volume != Badge::parse(source).volume {
            return Err(Error::Invalid);
        }
        let target = self.target(badge)?;
        if target.file {
            return Err(Error::NotDir);
        }
        // `target` chose the destination's volume, the source's too.
        Ok(target.object)
    }

    /// [`Request::Within`] on the `Dir` `here` (its badge; `base` its object):
    /// the moved `Dir`'s path relative to it, from its live parents now. The
    /// moved one needs READ and ENUMERATE, must be this server's (its badge
    /// read by ENDPOINT_BADGE), a folder, in `here`'s volume and at or beneath
    /// `base`; otherwise it names no path.
    pub(super) fn within(&mut self, here: u64, base: u64) -> Result<Reply, Error> {
        let (badge, rights) = match self.into.take() {
            Some(moved) => moved?,
            None => return Err(Error::Invalid),
        };
        if !rights.contains(Rights::READ | Rights::ENUMERATE) {
            return Err(Error::Permission);
        }
        let there = Badge::parse(badge);
        if there.file || there.volume != Badge::parse(here).volume {
            return Err(Error::Invalid);
        }
        // Gone, or of another disk's epoch: NotFound.
        let target = self.target(badge)?;
        if target.file {
            return Err(Error::Invalid);
        }
        let fs = self.fs();
        let base_path = fs.path(None, base).map_err(error)?;
        let path = fs.path(None, target.object).map_err(error)?;
        let (Some(base_path), Some(path)) = (base_path, path) else {
            return Err(Error::NotFound);
        };
        let rest = match base_path.as_str() {
            "/" => path.strip_prefix('/'),
            prefix => path.strip_prefix(prefix).and_then(|rest| match rest {
                "" => Some(""),
                rest => rest.strip_prefix('/'),
            }),
        };
        let rest = rest.ok_or(Error::NotFound)?;
        if rest.len() > MAX_WITHIN {
            return Err(Error::Invalid);
        }
        Ok(Reply::Within {
            path: String::from(rest),
        })
    }
}
