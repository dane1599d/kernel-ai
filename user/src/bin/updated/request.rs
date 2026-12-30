//! The person's `update`, asked through the shell (`modelchan::osupdate`): the
//! checks and writes of `step=update` (`disk.rs`), once the kernel says that
//! the person allowed this release.

use crate::{disk, folders::Folders, record, slot_of};
use alloc::{format, string::String};
use kabi::handle::Handle;
use modelchan::osupdate;
use user::{println, sys};

type Answer = Result<String, String>;

/// The answer to `text` from process `caller`, with no model at work if `idle`.
/// `undone` until told: this boot undid the last update.
pub fn answer(handle: Handle, undone: &mut bool, caller: u64, idle: bool, text: &str) -> String {
    let answer = match osupdate::parse(text) {
        Some(allowed) => install(handle, caller, idle, allowed),
        None => check(handle, undone, idle),
    };
    answer.unwrap_or_else(|why| {
        println!("updated: {why}");
        format!("err {}", osupdate::say(&why))
    })
}

fn check(handle: Handle, undone: &mut bool, idle: bool) -> Answer {
    let (running, next) = gate(handle, idle)?;
    if let Some(installed) = next.filter(|next| *next > running) {
        return Ok(format!("ok none {}", osupdate::installed(installed)));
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

fn install(handle: Handle, caller: u64, idle: bool, allowed: (u32, u64, u64)) -> Answer {
    let (release, badge, id) = allowed;
    let digest = termcore::once::digest_call(id, &osupdate::call_text(release));
    let checked = sys::once_check_for(caller, badge, &digest);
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

/// The release running and the one that can start from the other slot, if this
/// computer may take an update now.
fn gate(handle: Handle, idle: bool) -> Result<(u32, Option<u32>), String> {
    let info = sys::slot_info(handle, 1).map_err(|_| osupdate::NO_SLOTS)?;
    let active = slot_of(info.active)?;
    let other = active.other().ok_or(osupdate::NO_SLOTS)?;
    let record = record(handle)?;
    let (running, next) = (record.slot(active), record.slot(other).release_seq);
    let dirs = Folders::from_startup()?;
    let files = dirs.trust.is_some() && dirs.updates.is_some();
    osupdate::gate(running.successful, files, idle)?;
    let next = bootslot::may_boot(&record, other).then_some(next);
    Ok((running.release_seq, next))
}
