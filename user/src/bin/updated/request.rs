//! The person's `update`, asked through the shell (`modelchan::osupdate`): the
//! checks and writes of `step=update` (`disk.rs`), once the kernel says that
//! the person allowed this release.

use crate::{disk, folders::Folders, record, slot_of};
use alloc::{format, string::String};
use kabi::handle::Handle;
use modelchan::osupdate;
use user::{println, sys};

/// The answer to `text` from process `caller`, with no model at work if `idle`.
/// `undone` until told: this boot undid the last update.
pub fn answer(handle: Handle, undone: &mut bool, caller: u64, idle: bool, text: &str) -> String {
    let answer = match osupdate::parse(text) {
        Some(allowed) => install(handle, caller, idle, allowed),
        None => check(handle, undone, idle),
    };
    answer.unwrap_or_else(|why| {
        // Escaped: an unsigned disk's words stay inside this one line.
        println!("updated: {}", why.escape_debug());
        format!("err {}", osupdate::say(&why))
    })
}

fn check(handle: Handle, undone: &mut bool, idle: bool) -> Result<String, String> {
    let (running, installed) = gate(handle, idle)?;
    if let Some(release) = installed {
        return Ok(format!("ok none {}", osupdate::installed(release)));
    }
    if core::mem::take(undone) {
        return Ok(format!("ok none {}", osupdate::undone(running)));
    }
    let mut ready = None;
    let refused = disk::update(handle, false, |release, version| {
        ready = Some(format!("ok ready {release} {version}"));
        Err(String::new())
    });
    ready.map_or(refused.map(|_| String::new()), Ok)
}

fn install(handle: Handle, pid: u64, idle: bool, ask: (u32, u64, u64)) -> Result<String, String> {
    let (release, badge, id) = ask;
    let digest = termcore::once::digest_call(id, &osupdate::call_text(release));
    let checked = sys::once_check_for(pid, badge, &digest);
    checked.map_err(|why| format!("not allowed: {why:?}"))?;
    gate(handle, idle)?;
    // The shell restarts, once its log is saved.
    disk::update(handle, false, |found, _| {
        if found != release {
            return Err("The disk changed since you agreed. Type update again.".into());
        }
        println!("Copying. This can take a few minutes; leave the computer on.");
        Ok(())
    })?;
    Ok(format!("ok staged {release}"))
}

/// The release running and a newer one that waits for a restart, if this
/// computer may take an update now.
fn gate(handle: Handle, idle: bool) -> Result<(u32, Option<u32>), String> {
    let info = sys::slot_info(handle, 1).map_err(|_| osupdate::NO_SLOTS)?;
    let active = slot_of(info.active)?;
    active.other().ok_or(osupdate::NO_SLOTS)?;
    let record = record(handle)?;
    let running = record.slot(active);
    let dirs = Folders::from_startup()?;
    let files = dirs.trust.is_some() && dirs.updates.is_some();
    osupdate::gate(running.successful, files, idle)?;
    Ok((running.release_seq, bootslot::next_release(&record, active)))
}
