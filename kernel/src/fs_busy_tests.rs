//! `test=fs-busy`: a person's save while another caller's `fs` action is open
//! (`index` committing a batch, in the shipped system) waits a moment and
//! lands, never shows Busy (`fsproto::busy`, `user::kaifs::unbusy`).
//!
//! The kernel is the other caller, as in `fs-restart`: it opens an action on
//! the home folder, and a thread of its own commits it [`HOLD_MS`] later.
//! Meanwhile the shell's line saves a file through the one door. `fs` answers
//! its first change Busy until the kernel's action is committed; the shell
//! asks again and the save lands. Its console says it waited (xtask expects
//! that line, so a save that came after the hold cannot pass), and its reply
//! is the plain create's. The hold is under the 2 s backstop
//! (`fsproto::busy::TRIES` × `WAIT_MS`) from the shell's first Busy.

use crate::files_tests::ask;
use crate::{ipc, log, threads};
use alloc::string::String;
use core::sync::atomic::{AtomicU8, Ordering};
use fsproto::{Reply, Request};
use kabi::fs::HOME_USER;

const CASE: &str = "fs-busy";
const LINE: &str = "create busy.txt saying hello";
const SAVED: &str = "ok Done: file busy.txt created (was absent). undo";
/// How long the kernel's action stays open after the line is sent.
const HOLD_MS: u64 = 1_800;
/// The kernel's action's number.
const ACTION: u64 = 0xb057;

/// The releasing thread's outcome: not yet, committed, or refused.
static RELEASED: AtomicU8 = AtomicU8::new(0);
const COMMITTED: u8 = 1;
const REFUSED: u8 = 2;

fn release(_: usize) {
    threads::sleep_ms(HOLD_MS);
    let done = match ask(HOME_USER, Request::Commit) {
        Ok(Reply::Committed { .. }) => COMMITTED,
        other => {
            log!("{CASE}: the kernel's commit answered {other:?}");
            REFUSED
        }
    };
    RELEASED.store(done, Ordering::Release);
}

/// After `act_tests::check`'s `start`: the shell is up.
pub fn check() -> Result<(), &'static str> {
    if ask(HOME_USER, Request::Begin { action: ACTION })? != Reply::Done {
        return Err("fs-busy: the kernel's action did not begin");
    }
    threads::spawn("fs-busy", release, 0).map_err(|_| "fs-busy: no thread for the commit")?;
    let reply = ipc::call("shell", LINE.as_bytes(), 30_000)
        .map_err(|_| "fs-busy: the shell did not answer")?;
    let reply = String::from_utf8_lossy(&reply).into_owned();
    log!("{CASE}: {LINE:?} answered {:?}", reply.trim_end());
    while RELEASED.load(Ordering::Acquire) == 0 {
        threads::sleep_ms(20);
    }
    if RELEASED.load(Ordering::Acquire) != COMMITTED {
        return Err("fs-busy: the kernel's action was not committed");
    }
    // The plain create's answer, word for word: no Busy shown.
    if reply.trim_end() != SAVED {
        return Err("fs-busy: the save did not land, or showed Busy");
    }
    log!("{CASE}: a save while another caller's action was open waited for it and landed");
    Ok(())
}
