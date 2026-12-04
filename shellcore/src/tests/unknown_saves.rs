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
    // It ran: the note rides on the step's own line, which still says so.
    assert!(wire.starts_with("ok run #"), "{wire}");
    assert!(
        wire.contains("; #") && wire.contains("may not have landed"),
        "{wire}"
    );
    assert!(!wire.contains('\n'), "{wire}");
    says_unconfirmed(&shell);
    // The next step is its own.
    assert_eq!(step(&mut shell, badge, CPUS).matches("landed").count(), 0);
}

#[test]
fn an_asking_step_whose_commit_got_no_answer_still_reads_as_asked() {
    let (host, mut shell, badge) = with_agent();
    host.commit_unknown.set(true);
    let wire = step(&mut shell, badge, super::agentstep::RR);
    assert!(wire.starts_with("ok asked "), "{wire}");
    assert!(matches!(
        goalcore::reply::read(&wire),
        goalcore::reply::Reply::Asked(_)
    ));
    assert!(shell.desk_ask_waiting(), "the card is still up");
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
    let why = settings(&mut shell, &host, "appearance-set theme light").unwrap();
    told(&why, &shell);
}

#[test]
fn a_restart_window_click_whose_commit_got_no_answer_is_not_told_done() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    let why = settings(&mut shell, &host, "restart-window 120 240").unwrap();
    told(&why, &shell);
}

#[test]
fn a_keep_running_click_whose_commit_got_no_answer_is_not_told_done() {
    let host = FakeHost::new();
    host.lists_services.set(true);
    *host.services.borrow_mut() = alloc::vec![(String::from("notes"), true)];
    let mut shell = shell(&host);
    let why = settings(&mut shell, &host, "keep-running on notes").unwrap();
    told(&why, &shell);
}

#[test]
fn a_grant_click_whose_commit_got_no_answer_is_not_told_done() {
    const LIST: &str = r#"effect 1 call({name: "fs_list", args: "{path: \"\"}"})"#;
    let host = super::effects::host();
    let mut shell = shell(&host);
    assert!(shell.run_effects("files", LIST)[0].outcome.is_ok());
    let why = settings(&mut shell, &host, "grants-revoke files fs_list").unwrap();
    told(&why, &shell);
}

#[test]
fn a_memory_proposals_click_whose_commit_got_no_answer_is_not_told_done() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    let why = settings(&mut shell, &host, "memory-proposals off").unwrap();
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
    let why = settings(&mut shell, &host, "net-revoke 1").unwrap();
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
    // As the line that ran it, or the card's answer, says it.
    assert!(held.ok, "{held:?}");
    let said = shell.say_not_landed(held);
    assert!(!said.ok, "{said:?}");
    told(&said.text, &shell);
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

#[test]
fn an_asked_step_allowed_with_no_answer_to_its_commit_is_waited_as_ran_with_the_note() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    let manifest = kaiagent::Manifest::parse(
        "kai-app 1\nid files-agent\nabi 1.0\nagent 1\nclass background\n\
         model tokens/day=50000 kv=1024 pool=64m\nactions fs_create\n\
         memory none\nnet none\n",
    )
    .unwrap();
    let badge = u64::from(shell.roster_mut().install(manifest).unwrap().badge());
    host.one_action.set(true);
    let create = r#"{"name":"fs_create","arguments":{"path":"a.txt","text":"x"}}"#;
    let asked = step(&mut shell, badge, create);
    assert!(asked.starts_with("ok asked "), "{asked}");
    let card = shell.eval_console(termcore::menu::TAKE_CARD);
    let menu = termcore::menu::Menu::decode(&card.to_wire()).expect("the agent's card");
    let once = host.mint(menu.id, menu.call());
    host.commit_unknown.set(true);
    shell.eval_console(&format!("answer {} allow once={once}", menu.id));
    let told = step(&mut shell, badge, &format!("wait {}", menu.id));
    // It ran: told so, with the note on the line, not "did not land".
    assert!(told.starts_with("ok ran #"), "{told}");
    assert!(
        told.contains("; its file changes may not have landed"),
        "{told}"
    );
    assert!(!told.contains("did not land"), "{told}");
}

/// The entries a card's answer did not push stay as they were: a later line's
/// entry, saved by the same write, is not "may not have landed".
fn later_entry_stays(shell: &mut Shell) -> u64 {
    let later = shell.take_id();
    shell.record(later, "a later line", "script", "ran");
    later
}

fn unmarked(shell: &Shell, id: u64) {
    let outcome = &shell.log.get(id).unwrap().outcome;
    assert!(!outcome.contains("may not have landed"), "{outcome}");
}

#[test]
fn a_network_allow_marks_its_own_entry_and_not_a_later_one() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    assert_eq!(
        shell.net_connect("weather", API, CEILING),
        crate::NetConnect::Asked
    );
    let card = shell.eval_console(termcore::menu::TAKE_CARD);
    let menu = termcore::menu::Menu::decode(&card.to_wire()).unwrap();
    let later = later_entry_stays(&mut shell);
    let once = host.mint(menu.id, menu.call());
    host.commit_unknown.set(true);
    shell.eval_console(&format!("answer {} allow once={once}", menu.id));
    assert!(
        shell
            .log
            .get(menu.id)
            .unwrap()
            .outcome
            .contains("may not have landed")
    );
    unmarked(&shell, later);
}

#[test]
fn an_install_allowed_marks_its_own_entry_and_not_a_later_one() {
    let (host, mut shell) = super::agentinstall::offered();
    let asked = shell.eval("install notes-agent");
    let later = later_entry_stays(&mut shell);
    host.commit_unknown.set(true);
    super::agentinstall::allow(&host, &mut shell, &asked);
    let install = super::agentinstall::installed_entry(&shell);
    assert!(
        shell
            .log
            .get(install)
            .unwrap()
            .outcome
            .contains("may not have landed")
    );
    unmarked(&shell, later);
}

#[test]
fn an_install_approved_from_the_panel_shows_the_note_not_that_it_did_not_run() {
    let (host, mut shell) = super::agentinstall::offered();
    shell.eval_panel("install notes-agent");
    let card = shell.eval_console(termcore::menu::TAKE_CARD);
    let menu = termcore::menu::Menu::decode(&card.to_wire()).unwrap();
    let once = host.mint(menu.id, menu.call());
    host.commit_unknown.set(true);
    shell.eval_console(&format!("answer {} allow once={once}", menu.id));
    let (ran, line) = shell.take_card_result().expect("the panel is told");
    assert!(ran && line.contains("may not have landed"), "{ran} {line}");
    assert!(!line.contains("did not run"), "{line}");
    assert!(shell.roster_mut().by_name("notes-agent").is_some());
}

#[test]
fn a_send_approved_from_the_panel_shows_its_held_line_and_the_note() {
    let call = serde_json::json!({
        "name": "net_send",
        "arguments": {"host": "hooks.example", "path": "/hook", "text": "hello"},
    });
    let (host, mut shell) = super::act::with_calls(alloc::vec![Ok(llmproto::act::parse(
        &call.to_string()
    )
    .unwrap())]);
    host.send_fits.set(true);
    shell.eval_panel("send hello to hooks.example/hook");
    let card = shell.eval_console(termcore::menu::TAKE_CARD);
    let menu = termcore::menu::Menu::decode(&card.to_wire()).unwrap();
    let once = host.mint(menu.id, menu.call());
    host.commit_unknown.set(true);
    shell.eval_console(&format!("answer {} allow once={once}", menu.id));
    let (ran, line) = shell.take_card_result().expect("the panel is told");
    assert!(ran, "{line}");
    assert!(line.starts_with("Sending to hooks.example"), "{line}");
    assert!(line.contains("may not have landed"), "{line}");
}
