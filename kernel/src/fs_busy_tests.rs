//! `test=fs-busy`: a person's save while another caller's `fs` action is open
//! (`index` committing a batch, in the shipped system) waits a moment and
//! lands, never shows Busy (`fsproto::busy`, `user::kaifs::unbusy`).
//!
//! The kernel is the other caller, as in `fs-restart`: it opens an action on
//! the home folder and commits it [`HOLD_MS`] later. Meanwhile a thread of its
//! own sends the shell's line, which saves a file through the one door. `fs`
//! answers its first change Busy until the kernel's action is committed; the
//! shell asks again and the save lands. Its console says it waited (xtask
//! expects that line, so a save that came after the hold cannot pass), and its
//! reply is the plain create's. The hold is under the 2 s backstop
//! (`fsproto::busy::TRIES` × `WAIT_MS`) from the shell's first Busy.
//!
//! The case's own thread holds and commits, and decodes `fs`'s replies: it runs
//! on the boot stack. A spawned thread's stack (`threads::STACK_PAGES`) is too
//! small for an unoptimized `Reply` decode, so the line's thread only moves the
//! shell's bytes.

use crate::files_tests::ask;
use crate::{ipc, log, threads};
use alloc::string::String;
use alloc::vec::Vec;
use fsproto::{Reply, Request};
use kabi::fs::HOME_USER;
use spin::Mutex;

const CASE: &str = "fs-busy";
const LINE: &str = "create busy.txt saying hello";
const SAVED: &str = "ok Done: file busy.txt created (was absent). undo";
/// How long the kernel's action stays open after the line is sent.
const HOLD_MS: u64 = 1_800;
/// The kernel's action's number.
const ACTION: u64 = 0xb057;
/// How long the case waits for the shell's answer once it committed.
const ANSWER_MS: u64 = 30_000;

/// The shell's answer to the line, once it came: its bytes, or `None` when the
/// call failed.
static ANSWER: Mutex<Option<Option<Vec<u8>>>> = Mutex::new(None);

fn send_line(_: usize) {
    let answer = ipc::call("shell", LINE.as_bytes(), ANSWER_MS).ok();
    *ANSWER.lock() = Some(answer);
}

/// After `act_tests::check`'s `start`: the shell is up.
pub fn check() -> Result<(), &'static str> {
    if ask(HOME_USER, Request::Begin { action: ACTION })? != Reply::Done {
        return Err("fs-busy: the kernel's action did not begin");
    }
    threads::spawn("fs-busy", send_line, 0).map_err(|_| "fs-busy: no thread for the line")?;
    threads::sleep_ms(HOLD_MS);
    match ask(HOME_USER, Request::Commit)? {
        Reply::Committed { .. } => {}
        other => {
            log!("{CASE}: the kernel's commit answered {other:?}");
            return Err("fs-busy: the kernel's action was not committed");
        }
    }
    let mut waited = 0;
    let answer = loop {
        if let Some(answer) = ANSWER.lock().take() {
            break answer;
        }
        if waited >= ANSWER_MS {
            return Err("fs-busy: the shell did not answer");
        }
        threads::sleep_ms(20);
        waited += 20;
    };
    let reply = answer.ok_or("fs-busy: the shell did not answer")?;
    let reply = String::from_utf8_lossy(&reply).into_owned();
    log!("{CASE}: {LINE:?} answered {:?}", reply.trim_end());
    // The plain create's answer, word for word: no Busy shown.
    if reply.trim_end() != SAVED {
        return Err("fs-busy: the save did not land, or showed Busy");
    }
    log!("{CASE}: a save while another caller's action was open waited for it and landed");
    Ok(())
}
