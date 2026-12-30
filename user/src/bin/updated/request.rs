//! The person's `update`, asked through the shell (`modelchan::osupdate`): the checks
//! of `disk.rs` and, once the kernel says they allowed this release, its writes.

use crate::{disk, folders::Folders, record, restore::Outcome, slot_of};
use alloc::{format, string::String};
use kabi::handle::Handle;
use modelchan::osupdate;
use user::{println, sys};

/// The answer to `text` from process `pid`, with no model at work if `idle`.
/// `last` is how this start left the update before, `None` if it failed to.
pub fn answer(on: Handle, last: &mut Option<Outcome>, pid: u64, idle: bool, text: &str) -> String {
    let asked = osupdate::parse(text);
    let allowed = asked.map_or(Ok(()), |(release, badge, id)| {
        let digest = termcore::once::digest_call(id, &osupdate::call_text(release));
        sys::once_check_for(pid, badge, &digest)
    });
    let allowed = allowed.map_err(|why| format!("not allowed: {why:?}"));
    let answer = allowed.and_then(|()| match (gate(on, last, idle)?, asked) {
        (_, Some((release, ..))) => install(on, release),
        (Some(words), None) => Ok(format!("ok none {words}")),
        (None, None) => check(on),
    });
    answer.unwrap_or_else(|why| {
        // Escaped: an unsigned disk's words stay inside this one line.
        println!("updated: {}", why.escape_debug());
        format!("err {}", osupdate::say(&why))
    })
}

fn check(handle: Handle) -> Result<String, String> {
    let mut ready = None;
    let refused = disk::update(handle, false, |release, version| {
        ready = Some(format!("ok ready {release} {version}"));
        Err(String::new())
    });
    ready.map_or(refused.map(|_| String::new()), Ok)
}

fn install(handle: Handle, release: u32) -> Result<String, String> {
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

/// If this computer may take an update now, what to say before the disk is
/// looked at: a newer release waits for a restart, or the last one was undone.
fn gate(handle: Handle, last: &mut Option<Outcome>, idle: bool) -> Result<Option<String>, String> {
    let info = sys::slot_info(handle, 1).map_err(|_| osupdate::NO_SLOTS)?;
    let active = slot_of(info.active)?;
    active.other().ok_or(osupdate::NO_SLOTS)?;
    let record = record(handle)?;
    let running = record.slot(active);
    let dirs = Folders::from_startup()?;
    let files = dirs.trust.is_some() && dirs.updates.is_some();
    osupdate::gate(running.successful, files, last.is_some(), idle)?;
    let installed = bootslot::next_release(&record, active).map(osupdate::installed);
    let undone = last.replace(Outcome::Nothing) == Some(Outcome::Restored);
    Ok(installed.or(undone.then(|| osupdate::undone(running.release_seq))))
}
