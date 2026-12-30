//! What the shell asks `updated` when a person types `update`, and the answers.
//!
//! - `update`: `ok ready <release> <version>`, `ok none <words>` or `err <words>`;
//! - `update install <release> once=<badge> id=<entry>`: `ok staged <release>`
//!   or `err <words>`. The badge is the person's Allow, for the kernel to check.

use alloc::{format, string::String};

pub const CHECK: &str = "update";
pub const NO_SLOTS: &str = "This computer cannot update itself from here.";
const UNSETTLED: &str = "This release is still being checked. Use the computer for about 10 minutes, or leave it on for 40, then type update again.";
const NO_FILES: &str =
    "Your files' disk is missing, so an update could not be undone. Nothing was changed.";
const UNCLEAN: &str = "The last update is not cleaned up yet. Restart, then type update again.";
const MODELS_BUSY: &str = "A model is being copied or tried. Type update when it is done.";
const NO_DISK: &str = "No update disk found. Attach it, restart, and type update.";
const NOT_OURS: &str = "This disk is not a Kernel AI update.";
const OLD: &str = "This update file is too old, or the clock is wrong. Download it again.";
const UNSIGNED: &str = "This update is not signed by Kernel AI. Nothing was changed.";
const DAMAGED: &str =
    "The update file is damaged. Nothing was changed; the computer still starts as before.";

/// How a refusal's log line starts (`updated`'s and `kaituf`'s), and the
/// person's words for it. Metadata older than the kept one makes an old file.
const SAID: &[(&str, &str)] = &[
    ("no update disk", NO_DISK),
    ("update disk: ", NOT_OURS),
    ("refused: not found", NOT_OURS),
    ("refused: expired", OLD),
    ("refused: bad version", OLD),
    ("refused: malformed", UNSIGNED),
    ("refused: unsupported key", UNSIGNED),
    ("refused: below the signature", UNSIGNED),
    ("refused: length or hash", UNSIGNED),
    ("refused: slot.img does not match", DAMAGED),
    ("refused: targets/slot.img is ", DAMAGED),
    ("refused: the update disk has no ", DAMAGED),
];

/// The person's words for a refusal, from its log line or a sentence already in them.
pub fn say(why: &str) -> String {
    // Only `updated`'s own line: a `kaituf` error may quote an unsigned disk.
    let ours = why.strip_prefix("refused: release ");
    let newest = ours.and_then(|ours| ours.split_once(" is not newer than ")?.1.split(' ').next());
    if let Some(newest) = newest.and_then(|newest| newest.parse::<u32>().ok()) {
        return format!("You already have release {newest} or newer.");
    }
    match SAID.iter().find(|(start, _)| why.starts_with(start)) {
        Some((_, words)) => String::from(*words),
        None if why.ends_with('.') => String::from(why),
        None => format!("The update did not finish ({why}). Your files are unchanged."),
    }
}

/// Whether the running system may take an update now, or the first reason not. Not
/// `clean`: a new one would drop the snapshot the last may yet be undone from.
pub fn gate(settled: bool, files: bool, clean: bool, idle: bool) -> Result<(), &'static str> {
    settled.then_some(()).ok_or(UNSETTLED)?;
    files.then_some(()).ok_or(NO_FILES)?;
    clean.then_some(()).ok_or(UNCLEAN)?;
    idle.then_some(()).ok_or(MODELS_BUSY)
}

pub fn installed(release: u32) -> String {
    format!("Release {release} is installed. Type restart to start it.")
}

/// Said once, after a trial that did not hold; `running` is the release before.
pub fn undone(running: u32) -> String {
    let what = "Your files are unchanged; settings and apps changed since the update were undone.";
    format!("The last update did not work, so the computer went back to release {running}. {what}")
}

/// The call the card shows, its Allow names, and `updated` has checked.
pub fn call_text(release: u32) -> String {
    format!("update_install({release})")
}

pub fn install(release: u32, badge: u64, id: u64) -> String {
    format!("{CHECK} install {release} once={badge} id={id}")
}

/// [`install`]'s release, badge and entry.
pub fn parse(request: &str) -> Option<(u32, u64, u64)> {
    let words = request.strip_prefix("update install ")?;
    let (release, rest) = words.split_once(" once=")?;
    let (badge, id) = rest.split_once(" id=")?;
    Some((release.parse().ok()?, badge.parse().ok()?, id.parse().ok()?))
}

/// An `ok ready` answer's release and version.
pub fn ready(answer: &str) -> Option<(u32, &str)> {
    let (release, version) = answer.strip_prefix("ok ready ")?.split_once(' ')?;
    Some((release.parse().ok()?, version))
}

/// How long the shell waits for an update's request, or `None` for another
/// one. An install writes a whole slot: just under the kernel's 300 s a call.
pub fn wait_ms(request: &str) -> Option<u64> {
    let install = parse(request).map(|_| 290_000);
    install.or_else(|| (request == CHECK).then_some(30_000))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asker::Asker;

    #[test]
    fn a_gate_and_a_refusal_give_the_persons_words() {
        assert_eq!(gate(true, true, true, true), Ok(()));
        assert_eq!(gate(false, true, true, true), Err(UNSETTLED));
        assert_eq!(gate(true, false, true, true), Err(NO_FILES));
        assert_eq!(gate(true, true, false, true), Err(UNCLEAN));
        assert_eq!(gate(true, true, true, false), Err(MODELS_BUSY));
        assert_eq!(say(UNSETTLED), UNSETTLED);
        let older = "refused: release 2 is not newer than 3 (anti-rollback)";
        assert_eq!(say(older), "You already have release 3 or newer.");
        let forged = "refused: malformed metadata: unsupported spec_version x is not newer than 9";
        assert_eq!(say(forged), UNSIGNED);
        assert_eq!(say("refused: expired: timestamp"), OLD);
        assert!(say("SLOT_WRITE: Busy").contains("did not finish (SLOT_WRITE: Busy)"));
    }

    #[test]
    fn only_the_shell_may_ask_and_the_longest_request_fits() {
        let longest = install(u32::MAX, u64::MAX, u64::MAX);
        assert_eq!(parse(&longest), Some((u32::MAX, u64::MAX, u64::MAX)));
        // `updated`'s request buffer (`REQUEST` in its `serve`).
        assert!(longest.len() <= 128, "{}", longest.len());
        for request in [CHECK, &longest] {
            assert!(Asker::Shell.may_ask(request).is_ok());
            assert!(Asker::Window.may_ask(request).is_err());
            assert!(Asker::Other.may_ask(request).is_err());
        }
    }
}
