//! `/system/apps` (`dir=apps`), every app's saved state, one folder an app:
//! what a call on its fixed root may do.

use crate::Server;
use fsproto::{Error, Request};
use kaifs::BlockDev;

impl<D: BlockDev> Server<D> {
    /// `/system/apps` is every app's saved state, one folder an app, and the
    /// plan line's `dir=apps` hands the root (its badge is fixed): through it
    /// the one request allowed is an open of the caller's own folder, by its
    /// exact process name. A sibling, `..`, a longer path, a listing or a
    /// rename is refused, so the handle that open mints, beneath which `..`
    /// stops, is all an app ever reaches.
    pub(crate) fn own_folder_only(&self, caller: u64, request: &Request) -> Result<(), Error> {
        let Request::Open { path, .. } = request else {
            return Err(Error::Permission);
        };
        let mut name = [0; kabi::MAX_NAME];
        let len = (self.name_of)(caller, &mut name).ok_or(Error::Permission)?;
        match core::str::from_utf8(name.get(..len).ok_or(Error::Permission)?) {
            Ok(name) if path == name && kaifs::items::valid_name(name) => Ok(()),
            _ => Err(Error::Permission),
        }
    }
}
