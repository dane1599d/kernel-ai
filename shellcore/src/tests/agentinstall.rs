//! Installing a packaged agent (agents plan P4c-2): it always asks, on a card
//! the shell makes; nothing changes before the Allow; the Allow installs only
//! the package it was asked for; and a step that fails takes the badge back.

use super::act::with_calls;
use super::agentstep::{manifest, step};
use super::*;
use termcore::menu::{Answer, Menu};

pub(super) const SHA: [u8; 32] = [0xab; 32];
pub(super) const CALL: &str = "pkg_install(\"notes-agent\")";

pub(super) fn hex(sha: &[u8; 32]) -> String {
    sha.iter().map(|b| format!("{b:02x}")).collect()
}

pub(super) fn answer(host: &FakeHost, request: &str, said: Result<&str, &str>) {
    let said = said.map(String::from).map_err(String::from);
    host.agent_pkg.borrow_mut().push((request.into(), said));
}

/// `pkg` offers `notes-agent` from the image at `sha`.
pub(super) fn offers(host: &FakeHost, sha: &[u8; 32], may_run: &str) {
    host.agent_pkg
        .borrow_mut()
        .retain(|(asked, _)| asked != "agent-manifest notes-agent");
    let text = format!(
        "notes-agent sha256={} place=image may-run={may_run}\n{}",
        hex(sha),
        manifest().format()
    );
    answer(host, "agent-manifest notes-agent", Ok(&text));
}

/// A shell reconciled with a `pkg` that installs no agent and offers
/// `notes-agent`, which installs as generation 3.
pub(super) fn offered() -> (Rc<FakeHost>, Shell) {
    let host = FakeHost::new();
    answer(&host, "agent-list", Ok(""));
    offers(&host, &SHA, "yes");
    let install = format!("agent-install notes-agent sha256={} badge=5", hex(&SHA));
    answer(
        &host,
        &install,
        Ok("notes-agent generation 3 from 2 as p-0a1b2c3d4e5f"),
    );
    let mut shell = shell(&host);
    assert!(shell.reconcile_agents());
    (host, shell)
}

pub(super) fn requests(host: &FakeHost) -> Vec<String> {
    host.agent_asked.borrow().clone()
}

/// Whether anything was minted, saved, told or installed.
fn changed(host: &FakeHost, shell: &mut Shell) -> bool {
    host.agents_file.borrow().as_deref() != Some("kai-agents 1\nnext 5\n")
        || shell.roster_mut().by_name("notes-agent").is_some()
        || shell.roster_mut().next_badge() != agentid::FIRST_PACKAGED
        || requests(host)
            .iter()
            .any(|a| a.starts_with("llm ") || a.contains("agent-install"))
}

pub(super) fn allow(host: &FakeHost, shell: &mut Shell, asked: &Reply) -> Reply {
    let id = asked.confirm.expect("a card");
    let once = host.mint(id, CALL);
    shell.eval_console(&format!("answer {id} allow once={once}"))
}

/// The typed line asks on a card made from counts, its highlight on Deny,
/// and nothing changes until the answer.
#[test]
fn an_agent_install_asks_on_its_own_card() {
    let (host, mut shell) = offered();
    let asked = shell.eval("install notes-agent");
    let menu = Menu::decode(&asked.to_wire()).expect("a card");
    assert_eq!(
        menu.question(),
        "pkg_install(\"notes-agent\")? It acts while you are away: 2 actions, memory none, net none."
    );
    assert_eq!(menu.call(), CALL);
    assert_eq!(menu.selected(), Answer::Deny);
    assert!(!changed(&host, &mut shell), "{:?}", requests(&host));
    let shown = shell.eval_console(&format!("answer {} show", asked.confirm.unwrap()));
    assert!(shown.text.contains("actions cpus set_policy"), "{shown:?}");
    assert!(shown.text.contains("tokens/day=50000"), "{shown:?}");
}

/// The Allow mints the badge with the file saved first, tells llm, then
/// has pkg install that package by its SHA-256 under the badge.
#[test]
fn the_allow_installs_the_package_it_asked_for() {
    let (host, mut shell) = offered();
    let asked = shell.eval("install notes-agent");
    let done = allow(&host, &mut shell, &asked);
    assert!(done.ok, "{done:?}");
    assert_eq!(
        done.text,
        "Installed agent notes-agent (badge 5); it runs now."
    );
    let agent = shell.roster_mut().by_name("notes-agent").unwrap();
    assert_eq!(agent.id().badge(), 5);
    let line = format!("kai-agents 1\nnext 6\nagent 5 notes-agent {}\n", hex(&SHA));
    assert_eq!(host.agents_file.borrow().as_deref(), Some(line.as_str()));
    let order: Vec<String> = requests(&host)
        .into_iter()
        .filter(|a| a.starts_with("llm") || a.contains("agent-install"))
        .collect();
    let install = format!("pkg agent-install notes-agent sha256={} badge=5", hex(&SHA));
    assert_eq!(
        order,
        [format!("llm agent-add 5\n{}", manifest().format()), install]
    );
    let logged = shell.log.entries().any(|e| {
        e.consent == "yes"
            && e.changes
                .iter()
                .any(|c| c.res == "agent notes-agent badge 5")
    });
    assert!(logged, "{}", shell.log.text());
}

/// A Deny leaves one declined line and burns no badge.
#[test]
fn a_deny_leaves_nothing() {
    let (host, mut shell) = offered();
    let asked = shell.eval("install notes-agent");
    let said = shell.eval_console(&format!("answer {} deny", asked.confirm.unwrap()));
    assert!(said.text.contains("not run"), "{said:?}");
    assert!(!changed(&host, &mut shell), "{:?}", requests(&host));
    assert!(shell.log.text().contains("declined"));
}

/// The Allow is bound to the package the card was made from: another one
/// offered by then installs nothing.
#[test]
fn a_package_changed_after_the_card_is_not_installed() {
    let (host, mut shell) = offered();
    let asked = shell.eval("install notes-agent");
    offers(&host, &[1; 32], "yes");
    let refused = allow(&host, &mut shell, &asked);
    assert!(
        !refused.ok && refused.text.contains("changed"),
        "{refused:?}"
    );
    assert!(!changed(&host, &mut shell), "{:?}", requests(&host));
}

/// An agent no plan line runs from a package is never asked about.
#[test]
fn an_agent_that_may_not_run_is_not_asked() {
    let (host, mut shell) = offered();
    offers(&host, &SHA, "no");
    let refused = shell.eval("install notes-agent");
    assert!(refused.confirm.is_none() && !refused.ok, "{refused:?}");
    assert!(refused.text.contains("may not run"), "{refused:?}");
}

/// A step after the badge that fails takes the badge back off the roster
/// and out of the file, and tells llm it is retired.
#[test]
fn a_failed_install_takes_its_badge_back() {
    for llm_refuses in [false, true] {
        let (host, mut shell) = offered();
        let install = format!("agent-install notes-agent sha256={} badge=5", hex(&SHA));
        host.agent_pkg.borrow_mut().retain(|(a, _)| *a != install);
        answer(&host, &install, Err("the supervisor refused it"));
        if llm_refuses {
            let add = format!("llm agent-add 5\n{}", manifest().format());
            answer(&host, &add, Err("err badge 5 was retired"));
        }
        let asked = shell.eval("install notes-agent");
        let refused = allow(&host, &mut shell, &asked);
        assert!(!refused.ok, "{refused:?}");
        assert!(shell.roster_mut().by_name("notes-agent").is_none());
        assert_eq!(
            host.agents_file.borrow().as_deref(),
            Some("kai-agents 1\nnext 6\n")
        );
        assert!(requests(&host).contains(&String::from("llm agent-retire 5")));
        let installed = requests(&host).iter().any(|a| a.contains("agent-install"));
        assert_eq!(installed, !llm_refuses);
    }
}

/// An agent's own step may not install an agent.
#[test]
fn an_agent_may_not_install_an_agent() {
    let (_, mut shell) = offered();
    let text = "kai-app 1\nid helper\nabi 1.0\nagent 1\nclass background\n\
        model tokens/day=50000 kv=1024 pool=64m\nactions pkg_install\nmemory none\nnet none\n";
    let helper = kaiagent::Manifest::parse(text).unwrap();
    let badge = u64::from(shell.roster_mut().install(helper).unwrap().badge());
    let call = r#"{"name":"pkg_install","arguments":{"name":"notes-agent"}}"#;
    let wire = step(&mut shell, badge, call);
    assert!(wire.contains("may not install or remove agents"), "{wire}");
    assert!(shell.pending.is_none());
    assert!(shell.roster_mut().by_name("notes-agent").is_none());
}

/// `show agent <name>` lists what the card counts.
#[test]
fn show_agent_lists_the_manifest() {
    let (host, mut shell) = offered();
    let shown = shell.eval("show agent notes-agent");
    assert!(shown.ok, "{shown:?}");
    let want = format!("agent notes-agent, sha256 {}\nclass background", hex(&SHA));
    assert!(shown.text.starts_with(&want), "{shown:?}");
    assert!(!changed(&host, &mut shell));
}

/// One the act model picks asks on the same card.
#[test]
fn an_install_the_model_picks_asks_too() {
    let call = r#"{"name":"pkg_install","arguments":{"name":"notes-agent"}}"#;
    let (host, mut shell) = with_calls(alloc::vec![super::memory::call(call)]);
    answer(&host, "agent-list", Ok(""));
    offers(&host, &SHA, "yes");
    assert!(shell.reconcile_agents());
    let asked = shell.eval("put the notes agent on this machine");
    let menu = Menu::decode(&asked.to_wire()).expect("a card");
    assert!(menu.question().starts_with(CALL), "{}", menu.question());
    assert_eq!(menu.selected(), Answer::Deny);
    assert!(!changed(&host, &mut shell), "{:?}", requests(&host));
}
