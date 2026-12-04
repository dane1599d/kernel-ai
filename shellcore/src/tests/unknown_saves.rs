//! A log write whose Commit `fs` gave no answer to (#1903's other callers):
//! an agent's step, a cmode entry and the Models window's click are never told
//! "done" on a guess, and their entries say they may not have landed.

use super::agentstep::{CPUS, step, with_agent};
use super::*;

const SWITCH: [u8; 32] = [0xbb; 32];

fn says_unconfirmed(shell: &Shell) {
    let entry = shell.log.get(shell.log.last_id()).unwrap();
    assert!(
        entry.outcome.contains("may not have landed"),
        "{}",
        entry.outcome
    );
}

#[test]
fn an_agents_step_whose_commit_got_no_answer_is_not_told_done() {
    let (host, mut shell, badge) = with_agent();
    host.commit_unknown.set(true);
    let wire = step(&mut shell, badge, CPUS);
    assert!(wire.starts_with("err "), "{wire}");
    assert!(wire.contains("may not have landed"), "{wire}");
    says_unconfirmed(&shell);
    // The next step is its own.
    assert!(step(&mut shell, badge, CPUS).starts_with("ok run #"));
}

#[test]
fn a_cmode_entry_whose_commit_got_no_answer_is_not_told_done() {
    let host = FakeHost::new();
    super::cmode::start_cc(&host);
    let mut shell = shell(&host);
    assert!(shell.eval(":c").ok);
    host.commit_unknown.set(true);
    let made = shell.eval("I64 st = fs_create(\"a.txt\", \"one\");\nst");
    assert!(!made.ok, "{made:?}");
    assert!(made.text.contains("may not have landed"), "{made:?}");
    says_unconfirmed(&shell);
    // Its change stays, for an undo if it did land.
    assert!(shell.eval("undo").ok);
}

#[test]
fn a_model_click_whose_commit_got_no_answer_is_not_told_done() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    host.commit_unknown.set(true);
    let request = format!("use {}", comp_models::hex(&SWITCH));
    let answer = shell.models_change(crate::MODELS_APP, &request, true);
    let why = answer.unwrap_err();
    assert!(why.contains("may not have landed"), "{why}");
    says_unconfirmed(&shell);
}
