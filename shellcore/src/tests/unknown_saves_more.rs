//! More callers that told "done" after a log write `fs` gave no answer to the
//! Commit of (see `unknown_saves`): Settings' memory forget, and an app build's
//! result for the panel.

use super::*;
use crate::settings::SETTINGS_APP;

fn says_unconfirmed(shell: &Shell) {
    let entry = shell.log.get(shell.log.last_id()).unwrap();
    assert!(
        entry.outcome.contains("may not have landed"),
        "{}",
        entry.outcome
    );
}

#[test]
fn a_memory_forget_click_whose_commit_got_no_answer_is_not_told_done() {
    let (host, mut shell) = super::memory::with_memory("I use metric units");
    host.commit_unknown.set(true);
    // Ok, with the note: the page reads the real state back.
    let why = shell
        .settings(SETTINGS_APP, "memory-forget 1", true)
        .unwrap();
    assert!(why.contains("; #"), "{why}");
    assert!(why.contains("may not have landed"), "{why}");
    says_unconfirmed(&shell);
}

#[test]
fn an_app_build_whose_commit_got_no_answer_is_not_told_built() {
    let (host, mut shell) = super::appjob::background(alloc::vec![super::appjob::app()]);
    host.pkg_answers
        .borrow_mut()
        .push_back(Ok(String::from("0.0.1")));
    host.cc_builds
        .borrow_mut()
        .push_back(Ok(super::appjob::built()));
    assert!(shell.eval("make me a countdown timer app").ok);
    host.commit_unknown.set(true);
    let shown = super::appjob::answer(&host, &mut shell);
    let Some(crate::PanelResult::Done(line)) = shown else {
        panic!("{shown:?}");
    };
    assert!(line.starts_with("Built timer"), "{line}");
    assert!(line.contains("may not have landed"), "{line}");
}

#[test]
fn a_profile_click_is_saved_at_once_and_says_when_its_commit_got_no_answer() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    host.commit_unknown.set(true);
    let said = shell
        .settings(SETTINGS_APP, "profile-set quiet", true)
        .unwrap();
    assert!(said.starts_with("profile quiet (was default); #"), "{said}");
    assert!(said.contains("may not have landed"), "{said}");
    says_unconfirmed(&shell);
}

#[test]
fn a_standing_instruction_removed_by_click_is_saved_at_once_and_says_so() {
    let (host, mut shell) = super::standing::shell_with_notes_rule();
    host.commit_unknown.set(true);
    let said = shell
        .settings(SETTINGS_APP, "rules-remove S1", true)
        .unwrap();
    assert!(said.contains("Removed standing instruction S1"), "{said}");
    assert!(said.contains("may not have landed"), "{said}");
    says_unconfirmed(&shell);
}
