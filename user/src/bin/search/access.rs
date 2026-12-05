//! The caller's own `Dir` for a query (S3c; condition 5 of the S3 design, and
//! r260): it comes moved with the request, `fs` says which folder it is, and
//! only what it reaches is ranked or sent.
//!
//! - **Vouched by `fs`.** A copy of the caller's `Dir` goes to `fs` in a
//!   `Within` request on search's own home folder's `Dir`, and `fs` answers
//!   its path beneath home. `fs` refuses a handle it did not issue (another
//!   server's, routed to itself), a closed one, one from another disk, one on
//!   another volume, or one outside home: search never believes a caller's own
//!   answer about where its `Dir` is. Asked again for every query, never kept,
//!   so a folder renamed or trashed since is seen as it is now.
//! - **READ and ENUMERATE, DUPLICATE and TRANSFER.** A `Dir` that cannot list
//!   its names learns none from search either; and search copies it to ask
//!   `fs`, which needs the other two. One without them is refused plainly.
//! - **Ranked** over that folder alone ([`searchcore::access::Rooted`]).
//! - **Checked.** Each hit, while the limit fills, is opened through the
//!   caller's `Dir` (now known to be `fs`'s) and kept only when it is the very
//!   file the index holds there: a stale row is never returned.
//! - **Shown relative** to the caller's `Dir`: no folder above it is named.
//!
//! The `Dir` is the caller's: search only asks `fs` about it and opens through
//! it, READ alone, and closes it, and every handle a reply moved in, once the
//! query is answered. What went wrong is logged; the caller is told plainly.

use alloc::string::String;
use alloc::vec::Vec;
use fsproto::{How, Kind, Reply, Request};
use kabi::handle::{Handle, Kind as HandleKind, Rights};
use searchcore::Access;
use searchcore::access::Rooted;
use user::kaifs::ask;
use user::{println, sys};

/// Closes `handle` when dropped.
pub struct Held(pub Handle);

impl Drop for Held {
    fn drop(&mut self) {
        if self.0 != Handle::NONE {
            let _ = sys::handle_close(self.0);
        }
    }
}

/// What a caller is told when its `Dir` names no folder search indexes.
const NOT_A_FOLDER: &str = "the folder that came with the query is not one search can read";
/// The rights a caller's `Dir` needs: to read files and list names, and to be
/// copied and moved to `fs` for its `Within`.
const NEEDS: Rights = Rights::READ.union(Rights::ENUMERATE);
const COPIED: Rights = Rights::DUPLICATE.union(Rights::TRANSFER);

/// A caller's `Dir`, vouched for by `fs`, and the folder under home it is.
pub struct Caller {
    dir: Held,
    rooted: Rooted,
}

/// Why `fs` would not say where the caller's `Dir` is: logged, never sent.
fn refused(why: &str) -> String {
    println!("search: a query's Dir was refused: {why}");
    String::from(NOT_A_FOLDER)
}

impl Caller {
    /// The one `Dir` a request moved, among `moved`, which `fs` places
    /// beneath the home folder `home`. Every handle that came is closed when
    /// what this gives back is dropped, or at once on a refusal.
    pub fn from(moved: &[Handle], home: Handle) -> Result<Caller, String> {
        let mut held: Vec<Held> = moved.iter().map(|&h| Held(h)).collect();
        if held.len() != 1 {
            return Err(String::from("a query needs the caller's one Dir with it"));
        }
        let dir = held.remove(0);
        let info = sys::handle_info(dir.0).map_err(|e| refused(&alloc::format!("{e:?}")))?;
        if info.kind() != Some(HandleKind::Dir) || !info.rights().contains(NEEDS) {
            return Err(String::from(
                "a query needs a Dir that reads and lists with it",
            ));
        }
        if !info.rights().contains(COPIED) {
            return Err(String::from(
                "a query's Dir needs DUPLICATE and TRANSFER, so fs can say which folder it is",
            ));
        }
        // A copy goes to `fs`, which closes it; the caller's stays here for
        // the checks.
        let copy = sys::handle_dup(dir.0, NEEDS | Rights::TRANSFER)
            .map_err(|e| refused(&alloc::format!("copying it: {e:?}")))?;
        let within = within(home, copy).map_err(|why| refused(&why))?;
        let rooted = Rooted::under_home(&within).ok_or_else(|| refused(&within))?;
        Ok(Caller { dir, rooted })
    }
}

/// `fs`'s `Within` on `home` about `moved` (which goes to `fs`): the path.
fn within(home: Handle, moved: Handle) -> Result<String, String> {
    let bytes = fsproto::encode_request(&Request::Within);
    let mut reply = alloc::vec![0u8; fsproto::MAX_MESSAGE];
    let mut came = [Handle::NONE; kabi::handle::MAX_TRANSFER];
    let sent = sys::call_h(home, &bytes, &mut reply, 10_000, &[moved], &mut came);
    // Anything `fs`'s reply moved in is not search's to keep.
    for handle in came.into_iter().filter(|h| *h != Handle::NONE) {
        drop(Held(handle));
    }
    let (len, _) = sent.map_err(|e| {
        // Refused before it was taken: the copy is still here.
        let _ = sys::handle_close(moved);
        alloc::format!("Within: {e:?}")
    })?;
    match fsproto::decode_reply(&reply[..len]) {
        Ok(Reply::Within { path }) => Ok(path),
        other => Err(alloc::format!("Within: {other:?}")),
    }
}

impl Access for Caller {
    fn may_read(&mut self, path: &str) -> bool {
        self.rooted.may_read(path)
    }

    fn shown<'a>(&self, path: &'a str) -> Option<&'a str> {
        self.rooted.relative(path)
    }

    fn reaches(&mut self, path: &str, object: u64) -> bool {
        let Some(rel) = self.rooted.relative(path) else {
            return false;
        };
        let request = Request::Open {
            path: rel.into(),
            rights: Rights::READ.bits(),
            how: How::Existing,
        };
        match ask(self.dir.0, request) {
            Ok((reply, handle)) => {
                drop(handle.map(Held));
                // Beneath a `Dir` `fs` placed in home, so in home's volume: the
                // object is the one the index holds, or another file.
                matches!(reply, Reply::Opened(stat, _) if stat.kind == Kind::File && stat.object == object)
            }
            Err(_) => false,
        }
    }
}
