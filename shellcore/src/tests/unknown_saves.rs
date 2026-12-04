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

/// The reply says the change may not have landed, and so does its entry.
fn told(said: &str, shell: &Shell) {
    assert!(said.contains("may not have landed"), "{said}");
    says_unconfirmed(shell);
}

fn settings(shell: &mut Shell, host: &FakeHost, request: &str) -> Result<String, String> {
    host.commit_unknown.set(true);
    shell.settings(crate::settings::SETTINGS_APP, request, true)
}

#[test]
fn an_appearance_click_whose_commit_got_no_answer_is_not_told_done() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    let why = settings(&mut shell, &host, "appearance-set theme light").unwrap_err();
    told(&why, &shell);
}

#[test]
fn a_restart_window_click_whose_commit_got_no_answer_is_not_told_done() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    let why = settings(&mut shell, &host, "restart-window 120 240").unwrap_err();
    told(&why, &shell);
}

#[test]
fn a_keep_running_click_whose_commit_got_no_answer_is_not_told_done() {
    let host = FakeHost::new();
    host.lists_services.set(true);
    *host.services.borrow_mut() = alloc::vec![(String::from("notes"), true)];
    let mut shell = shell(&host);
    let why = settings(&mut shell, &host, "keep-running on notes").unwrap_err();
    told(&why, &shell);
}

#[test]
fn a_grant_click_whose_commit_got_no_answer_is_not_told_done() {
    const LIST: &str = r#"effect 1 call({name: "fs_list", args: "{path: \"\"}"})"#;
    let host = super::effects::host();
    let mut shell = shell(&host);
    assert!(shell.run_effects("files", LIST)[0].outcome.is_ok());
    let why = settings(&mut shell, &host, "grants-revoke files fs_list").unwrap_err();
    told(&why, &shell);
}

#[test]
fn a_memory_proposals_click_whose_commit_got_no_answer_is_not_told_done() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    let why = settings(&mut shell, &host, "memory-proposals off").unwrap_err();
    told(&why, &shell);
}

const API: &str = "api.weather.example";
const CEILING: &str = "proto:tcp,addrs:any,ports:443,hosts:weather.example";

/// Weather asks for `API`, and its card's Allow is given with its ONCE;
/// With `unknown`, `fs` gives no answer to the Commit of the log write it makes.
fn net_answered(host: &FakeHost, shell: &mut Shell, unknown: bool) -> Reply {
    assert_eq!(
        shell.net_connect("weather", API, CEILING),
        crate::NetConnect::Asked
    );
    let card = shell.eval_console(termcore::menu::TAKE_CARD);
    let menu = termcore::menu::Menu::decode(&card.to_wire()).unwrap();
    let once = host.mint(menu.id, menu.call());
    host.commit_unknown.set(unknown);
    shell.eval_console(&format!("answer {} allow once={once}", menu.id))
}

#[test]
fn a_network_allow_whose_commit_got_no_answer_is_not_told_done() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    let said = net_answered(&host, &mut shell, true);
    assert!(!said.ok, "{said:?}");
    told(&said.text, &shell);
}

#[test]
fn a_network_revoke_click_whose_commit_got_no_answer_is_not_told_done() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    assert!(net_answered(&host, &mut shell, false).ok);
    let why = settings(&mut shell, &host, "net-revoke 1").unwrap_err();
    told(&why, &shell);
}

#[test]
fn a_held_send_whose_commit_got_no_answer_is_not_told_done() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    let id = shell.next_id;
    shell.next_id += 1;
    let send = crate::outbox::Send {
        host: String::from("a.example"),
        path: String::from("/hook"),
        body: String::from("hello"),
    };
    host.commit_unknown.set(true);
    let held = shell.hold_send(id, "send hello", "net_send()", send, 5_000);
    assert!(!held.ok, "{held:?}");
    told(&held.text, &shell);
}

#[test]
fn a_quota_change_whose_commit_got_no_answer_is_not_told_done() {
    let json = r#"{"name":"agent_quota_set","arguments":{"agent":"goals","tokens":0}}"#;
    let (host, mut shell) =
        super::act::with_calls(alloc::vec![Ok(llmproto::act::parse(json).unwrap())]);
    host.commit_unknown.set(true);
    let said = shell.eval("set the quota of goals to 0 tokens a day");
    assert!(!said.ok, "{said:?}");
    told(&said.text, &shell);
}

#[test]
fn an_agent_install_whose_commit_got_no_answer_is_not_told_done() {
    let (host, mut shell) = super::agentinstall::offered();
    let asked = shell.eval("install notes-agent");
    host.commit_unknown.set(true);
    let said = super::agentinstall::allow(&host, &mut shell, &asked);
    assert!(!said.ok, "{said:?}");
    told(&said.text, &shell);
}

#[test]
fn an_agent_remove_whose_commit_got_no_answer_is_not_told_done() {
    let (host, mut shell) = super::agentremove::installed();
    host.commit_unknown.set(true);
    let said = shell.eval("remove notes-agent");
    assert!(!said.ok, "{said:?}");
    told(&said.text, &shell);
}

#[test]
fn a_cmode_save_whose_commit_got_no_answer_is_not_told_done() {
    let host = FakeHost::new();
    super::cmode::start_cc(&host);
    let mut shell = shell(&host);
    assert!(shell.eval(":c").ok);
    assert!(shell.eval("I64 st = 1;\nst").ok);
    host.commit_unknown.set(true);
    let said = shell.eval(":save demo");
    assert!(!said.ok, "{said:?}");
    told(&said.text, &shell);
}
