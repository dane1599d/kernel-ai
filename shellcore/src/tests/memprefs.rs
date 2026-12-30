//! Settings' memory-proposals switch (ADR 0013 question 5, `crate::memprefs`):
//! on by default; off, a memory the model proposes is refused while the
//! person's own "remember …" line still runs; the switch is a click only, is
//! saved across a restart, and `undo` turns it back.

use super::act::with_calls;
use super::memory::{call, on_disk, remember};
use super::*;
use crate::memprefs;
use crate::settings::SETTINGS_APP;
use crate::undo::{Inverse, inverse_word, parse_inverse};
use alloc::vec;

/// A line on which the model proposes a memory the line did not ask for.
const PROPOSES: &str = "convert 5 miles to km, I always use km";
const OFF: &str = "Not remembered: memory proposals are off in Settings";

fn off(shell: &mut Shell) {
    assert_eq!(
        shell.settings(SETTINGS_APP, "memory-proposals off", true),
        Ok(String::from("memory proposals off"))
    );
}

/// The model's proposal on `shell`, which `host` answers.
fn propose(host: &FakeHost, shell: &mut Shell) -> Reply {
    host.calls
        .borrow_mut()
        .push_back(remember("you prefer metric units"));
    shell.eval(PROPOSES)
}

#[test]
fn off_a_proposal_is_refused_and_the_persons_own_line_still_runs() {
    let (host, mut shell) = with_calls(vec![]);
    off(&mut shell);
    let refused = propose(&host, &mut shell);
    assert!(
        !refused.ok && refused.confirm.is_none() && refused.text.contains(OFF),
        "{refused:?}"
    );
    assert!(on_disk(&host).is_empty());
    host.calls
        .borrow_mut()
        .push_back(remember("the user likes metric"));
    let kept = shell.eval("remember that I use metric units");
    assert!(kept.ok && kept.confirm.is_none(), "{kept:?}");
    assert!(on_disk(&host).contains("I use metric units"));
}

#[test]
fn on_by_default_and_undo_of_off_turns_proposals_back_on() {
    let (host, mut shell) = with_calls(vec![]);
    assert_eq!(
        shell.settings(SETTINGS_APP, "file memory", false),
        Ok(String::from("kai-memprefs 1\nproposals on\n"))
    );
    assert!(host.memprefs_file.borrow().is_none(), "nothing saved yet");
    off(&mut shell);
    let entry = shell.log.get(shell.log.last_id()).unwrap();
    assert_eq!(entry.consent, "user-click:settings");
    assert_eq!(entry.script, "memory_proposals(false)");
    let undone = shell.eval("undo");
    assert!(undone.ok, "{undone:?}");
    assert_eq!(
        host.memprefs_file.borrow().as_deref(),
        Some("kai-memprefs 1\nproposals on\n")
    );
    let asked = propose(&host, &mut shell);
    assert!(asked.confirm.is_some(), "{asked:?}");
}

#[test]
fn the_switch_holds_across_a_restart() {
    let (host, mut shell) = with_calls(vec![]);
    off(&mut shell);
    assert_eq!(
        host.memprefs_file.borrow().as_deref(),
        Some("kai-memprefs 1\nproposals off\n")
    );
    let mut again = super::shell(&host);
    assert_eq!(
        again.settings(SETTINGS_APP, "file memory", false),
        Ok(memprefs::text(false))
    );
    let refused = propose(&host, &mut again);
    assert!(refused.text.contains(OFF), "{refused:?}");
    // On again, and so after the next restart.
    assert!(
        again
            .settings(SETTINGS_APP, "memory-proposals on", true)
            .is_ok()
    );
    let mut third = super::shell(&host);
    let asked = propose(&host, &mut third);
    assert!(asked.confirm.is_some(), "{asked:?}");
}

#[test]
fn a_file_that_cannot_be_read_or_is_out_of_shape_leaves_proposals_off() {
    let host = FakeHost::new();
    host.read_errors.borrow_mut().push("memprefs_read");
    let mut shell = super::shell(&host);
    assert!(propose(&host, &mut shell).text.contains(OFF));
    // Nor is the file written over: the switch holds until a restart.
    let on = shell.settings(SETTINGS_APP, "memory-proposals on", true);
    assert_eq!(
        on,
        Ok(String::from(
            "memory proposals on; it is not saved, so it holds until a restart"
        ))
    );
    assert!(host.memprefs_file.borrow().is_none());
    let host = FakeHost::new();
    *host.memprefs_file.borrow_mut() = Some(String::from("kai-memprefs 1\nproposals maybe\n"));
    let mut shell = super::shell(&host);
    assert!(propose(&host, &mut shell).text.contains(OFF));
}

#[test]
fn the_switch_is_a_click_and_its_words_are_exact() {
    let (host, mut shell) = with_calls(vec![]);
    let err = shell
        .settings(SETTINGS_APP, "memory-proposals off", false)
        .unwrap_err();
    assert!(err.contains("key or a click"), "{err}");
    for bad in [
        "memory-proposals",
        "memory-proposals maybe",
        "memory-proposals off now",
    ] {
        assert!(shell.settings(SETTINGS_APP, bad, true).is_err(), "{bad:?}");
    }
    assert!(
        shell
            .settings("notes", "memory-proposals off", true)
            .is_err()
    );
    assert!(host.memprefs_file.borrow().is_none());
    assert_eq!(
        shell.settings(SETTINGS_APP, "memory-proposals on", true),
        Ok(String::from("memory proposals are on already"))
    );
    for text in [
        "",
        "kai-memprefs 1",
        "kai-memprefs 1\nproposals off\nproposals on\n",
    ] {
        assert_eq!(memprefs::parse(text), None, "{text:?}");
    }
    for on in [true, false] {
        assert_eq!(memprefs::parse(&memprefs::text(on)), Some(on));
        let word = inverse_word(Some(Inverse::MemoryProposals { on }));
        assert!(matches!(
            parse_inverse(&word),
            Some(Some(Inverse::MemoryProposals { on: back })) if back == on
        ));
    }
}

/// r247: the model's own `undo` never turns proposals back on after the
/// person's click turned them off; the person's typed `undo` does.
#[test]
fn the_models_undo_never_turns_proposals_back_on() {
    let (host, mut shell) = with_calls(vec![call(r#"{"name":"undo","arguments":{"steps":1}}"#)]);
    off(&mut shell);
    let refused = shell.eval("never mind that");
    assert!(!refused.ok, "{refused:?}");
    assert!(
        refused
            .text
            .contains("would turn memory proposals back on, which only you may undo"),
        "{refused:?}"
    );
    assert!(!shell.memory_proposals());
    assert_eq!(
        host.memprefs_file.borrow().as_deref(),
        Some("kai-memprefs 1\nproposals off\n")
    );
    assert!(propose(&host, &mut shell).text.contains(OFF));
    assert!(shell.eval("undo").ok);
    assert!(shell.memory_proposals());
    assert_eq!(
        host.memprefs_file.borrow().as_deref(),
        Some("kai-memprefs 1\nproposals on\n")
    );
}
