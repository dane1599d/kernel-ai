//! `search_files` (S4): one `search 1` query to the `search` service, through
//! the route the plan line names `index`, with a copy of the shell's home
//! folder's `Dir` moved with it: READ and ENUMERATE, to rank and check through,
//! and DUPLICATE and TRANSFER, since search copies it to ask `fs` which folder
//! it is. Search ranks and returns only what that `Dir` reaches (S3c), so the
//! shell's query finds what the person's own files hold, and nothing it could
//! not read itself.

use crate::files::Files;
use alloc::format;
use alloc::string::String;
use kabi::handle::Rights;
use user::sys;

/// How long a query may take: an embedder under llm's lease, or a keyword pass.
const CALL_MS: u64 = 30_000;

/// The service's reply to `request`, or why there is none.
pub fn query(files: &Files, request: &str) -> Result<String, String> {
    let route = crate::routes::named("index")
        .ok_or_else(|| String::from(shellcore::searchrows::NOT_RUNNING))?;
    let home = files.home_dir()?;
    let dir = sys::handle_dup(
        home,
        Rights::READ | Rights::ENUMERATE | Rights::DUPLICATE | Rights::TRANSFER,
    )
    .map_err(|e| format!("the home folder's Dir could not be copied ({e:?})"))?;
    let mut reply = alloc::vec![0u8; kabi::MAX_MESSAGE];
    match sys::call_h(
        route,
        request.as_bytes(),
        &mut reply,
        CALL_MS,
        &[dir],
        &mut [],
    ) {
        Ok((len, _)) => Ok(String::from_utf8_lossy(&reply[..len.min(reply.len())]).into_owned()),
        Err(e) => {
            // A call refused before it was taken leaves the copy here.
            let _ = sys::handle_close(dir);
            Err(format!("search did not answer ({e:?})"))
        }
    }
}
