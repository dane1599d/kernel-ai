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

/// The id of the entry that installed an agent from its card.
pub(super) fn installed_entry(shell: &Shell) -> u64 {
    let installs = |e: &&crate::actlog::Entry| e.changes.iter().any(|c| c.action == "pkg_install");
    shell.log.entries().find(installs).expect("an install").id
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
        "pkg_install(\"notes-agent\")? It acts while you are away: 2 actions, 50000 tokens a day, memory none, net none."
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
    // The boot case reads the badge from the audit (P4d).
    let audit = host.audit.borrow();
    assert!(
        audit
            .iter()
            .any(|a| a.ends_with("; agent notes-agent is badge 5")),
        "{audit:?}"
    );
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

/// r261: an agent whose manifest's network is wider than its line allows is
/// refused by name before any card, and nothing changes.
#[test]
fn an_agent_whose_network_its_line_refuses_is_not_asked() {
    let (host, mut shell) = offered();
    offers(&host, &SHA, "net");
    let refused = shell.eval("install notes-agent");
    assert!(refused.confirm.is_none() && !refused.ok, "{refused:?}");
    assert!(
        refused
            .text
            .contains("its network is wider than its plan line allows"),
        "{refused:?}"
    );
    assert!(!changed(&host, &mut shell), "{:?}", requests(&host));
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
    // The model's pick says so first (ADR 0002 D6), as P1's card does.
    let question = menu.question();
    assert!(
        question.starts_with("The request did not ask for it: "),
        "{question}"
    );
    assert!(question.contains(CALL), "{question}");
    assert_eq!(menu.selected(), Answer::Deny);
    assert!(!changed(&host, &mut shell), "{:?}", requests(&host));
}

/// r242: an install data chose says where Kai took it from, first, never
/// the plain card a typed line gets.
#[test]
fn a_steered_install_says_where_kai_took_it_from() {
    let install = r#"{"name":"pkg_install","arguments":{"name":"notes-agent"}}"#;
    let view = r#"{"name":"ui_view","arguments":{"window":"notes"}}"#;
    let calls = alloc::vec![super::memory::call(view), super::memory::call(install)];
    let (host, mut shell) = with_calls(calls);
    super::ui::desktop(&host);
    answer(&host, "agent-list", Ok(""));
    offers(&host, &SHA, "yes");
    assert!(shell.reconcile_agents());
    let asked = shell.eval("look at notes and install notes-agent");
    let menu = Menu::decode(&asked.to_wire()).expect("a card");
    let question = menu.question();
    assert!(
        question.starts_with("Kai took it from what a window shows: "),
        "{question}"
    );
    assert!(question.contains(CALL), "{question}");
}

/// r242: the card counts rows, not patterns, marks a group whose rows are
/// not known, and gives the singular for one.
#[test]
fn the_card_counts_rows_and_marks_package_groups() {
    for (actions, counted) in [
        ("fs_*", "11 actions,"),
        ("fs_* cpus notes_*", "12 actions (1 whole group),"),
        ("cpus", "1 action,"),
        ("notes_add", "1 action,"),
        ("notes_add notes_delete", "2 actions,"),
        ("fs_read notes_add", "2 actions,"),
    ] {
        let (host, mut shell) = offered();
        let text = format!(
            "kai-app 1\nid notes-agent\nabi 1.0\nagent 1\nclass background\n\
             model tokens/day=50000 kv=1024 pool=64m\nactions {actions}\nmemory none\nnet none\n"
        );
        let head = format!("notes-agent sha256={} place=image may-run=yes\n", hex(&SHA));
        host.agent_pkg
            .borrow_mut()
            .retain(|(a, _)| a != "agent-manifest notes-agent");
        answer(
            &host,
            "agent-manifest notes-agent",
            Ok(&format!("{head}{text}")),
        );
        let asked = shell.eval("install notes-agent");
        let menu = Menu::decode(&asked.to_wire()).unwrap_or_else(|_| panic!("{asked:?}"));
        assert!(menu.question().contains(counted), "{}", menu.question());
    }
}

/// r242: an `agent-install` that gives no answer is asked about once: one
/// pkg installed at the allowed sha is logged as installed; one pkg still
/// cannot speak for stays off the roster, kept in the file for the next start.
#[test]
fn a_silent_install_is_settled_from_what_pkg_holds() {
    for pkg_speaks in [true, false] {
        let (host, mut shell) = offered();
        let install = format!("agent-install notes-agent sha256={} badge=5", hex(&SHA));
        host.agent_pkg.borrow_mut().retain(|(a, _)| *a != install);
        answer(&host, &install, Err(super::fake_agents::SILENT));
        // The card's fetch and the Allow's see the offer; the follow-up after
        // the silent install sees what pkg holds by then.
        let offer = host
            .agent_pkg
            .borrow()
            .iter()
            .find(|(a, _)| a == "agent-manifest notes-agent")
            .cloned();
        let (ask, offer) = offer.unwrap();
        let now = match pkg_speaks {
            true => Ok(format!(
                "notes-agent sha256={} place=installed may-run=yes\n{}",
                hex(&SHA),
                manifest().format()
            )),
            false => Err(String::from(super::fake_agents::SILENT)),
        };
        let queue = [
            (ask.clone(), offer.clone()),
            (ask.clone(), offer),
            (ask, now),
        ];
        host.agent_pkg_once.borrow_mut().extend(queue);
        let asked = shell.eval("install notes-agent");
        let done = allow(&host, &mut shell, &asked);
        let line = format!("kai-agents 1\nnext 6\nagent 5 notes-agent {}\n", hex(&SHA));
        assert_eq!(
            host.agents_file.borrow().as_deref(),
            Some(line.as_str()),
            "{done:?}"
        );
        let on_roster = shell.roster_mut().by_name("notes-agent").is_some();
        assert_eq!(on_roster, pkg_speaks, "{done:?}");
        assert_eq!(done.ok, pkg_speaks, "{done:?}");
        assert!(!requests(&host).contains(&String::from("llm agent-retire 5")));
    }
}

/// r242: a version is P1's; pkg's refusal other than "no such agent" is
/// told, never hidden behind P1's.
#[test]
fn routing_between_app_and_agent_installs() {
    let (host, mut shell) = offered();
    let p1 = shell.eval("install notes@2.0.0");
    assert!(
        !requests(&host).iter().any(|r| r.contains("notes@")),
        "{p1:?}"
    );
    host.agent_pkg
        .borrow_mut()
        .retain(|(a, _)| a != "agent-manifest notes-agent");
    answer(
        &host,
        "agent-manifest notes-agent",
        Err("its package does not check: bad signature"),
    );
    let refused = shell.eval("install notes-agent");
    assert_eq!(
        refused.text,
        "Not asked: its package does not check: bad signature"
    );
}

/// P5 task 14 (P5 plan question 10): the card is the install's ask for an
/// agent's hosts, so it names the network as the agent's record enforces it:
/// every host, whether the names under them are reached too, and
/// the bytes a day, never shortened. The memory, the tokens and the actions
/// go to `show` first; a network the card cannot name in full is not asked.
#[test]
fn the_card_names_the_whole_network_or_does_not_ask() {
    let asked = |actions: &str, net: &str| {
        let (host, mut shell) = offered();
        let text = format!(
            "kai-app 1\nid notes-agent\nabi 1.0\nagent 1\nclass background\n\
             model tokens/day=50000 kv=1024 pool=64m\nactions {actions}\nmemory read write\nnet {net}\n"
        );
        let head = format!("notes-agent sha256={} place=image may-run=yes\n", hex(&SHA));
        host.agent_pkg
            .borrow_mut()
            .retain(|(a, _)| a != "agent-manifest notes-agent");
        answer(
            &host,
            "agent-manifest notes-agent",
            Ok(&format!("{head}{text}")),
        );
        shell.eval("install notes-agent")
    };
    let question = |actions: &str, net: &str| {
        let asked = asked(actions, net);
        let menu = Menu::decode(&asked.to_wire()).unwrap_or_else(|_| panic!("{asked:?}"));
        let q = String::from(menu.question());
        assert!(q.len() <= termcore::menu::MAX_TEXT, "{q}");
        q
    };
    // One host, the default bytes a day: it names its subdomains too, and
    // the memory and the tokens go to `show`.
    assert_eq!(
        question("cpus", "proto:tcp,ports:443,hosts:example.org"),
        "pkg_install(\"notes-agent\")? It acts while you are away: 1 action, net example.org and subdomains 10 MiB/day."
    );
    // An exact host names itself alone, as today.
    assert_eq!(
        question("cpus", "proto:tcp,ports:443,hosts:example.org,match:exact"),
        "pkg_install(\"notes-agent\")? It acts while you are away: 1 action, 50000 tokens a day, net example.org 10 MiB/day."
    );
    let q = question("cpus", "proto:tcp,ports:443,hosts:a.example+b.example");
    assert!(
        q.contains("net a.example, b.example and subdomains 10 MiB/day"),
        "{q}"
    );
    // At the menu's limit the network alone is asked, in full; one byte over,
    // nothing is asked, and the install is refused by name.
    let base =
        "pkg_install(\"notes-agent\")? It acts while you are away: net  and subdomains 10 MiB/day.";
    let room = termcore::menu::MAX_TEXT - base.len();
    let at = format!("{}.example", "a".repeat(room - ".example".len()));
    let q = question(
        "fs_* cpus notes_*",
        &format!("proto:tcp,ports:443,hosts:{at}"),
    );
    assert_eq!(q.len(), termcore::menu::MAX_TEXT, "{q}");
    assert!(
        q.ends_with(&format!(": net {at} and subdomains 10 MiB/day.")),
        "{q}"
    );
    let over = format!("a{at}");
    let refused = asked(
        "fs_* cpus notes_*",
        &format!("proto:tcp,ports:443,hosts:{over}"),
    );
    assert_eq!(
        refused.text,
        "Not asked: notes-agent's network is too long to show on the card, so it can't be installed"
    );
    // Many hosts are never cut to some and a count: not asked either.
    let many: Vec<String> = (1..=8)
        .map(|n| format!("mirror-{n}.downloads.example"))
        .collect();
    let refused = asked(
        "cpus",
        &format!("proto:tcp,ports:443,hosts:{}", many.join("+")),
    );
    assert!(
        refused.text.contains("too long to show on the card"),
        "{}",
        refused.text
    );
}

/// r268: an install Kai picks keeps its reason on the card and names the
/// whole network. "The request did not ask for it" takes its short form when
/// the full one leaves no room; a reason naming where Kai read the call is
/// never cut, and then a typed install is asked instead; only a network too
/// long on its own is refused as one.
#[test]
fn a_picked_install_keeps_its_reason_and_its_whole_network() {
    let install = r#"{"name":"pkg_install","arguments":{"name":"notes-agent"}}"#;
    let view = r#"{"name":"ui_view","arguments":{"window":"notes"}}"#;
    let picked = |steered: bool, net: &str| {
        let mut calls = alloc::vec![super::memory::call(install)];
        if steered {
            calls.insert(0, super::memory::call(view));
        }
        let (host, mut shell) = with_calls(calls);
        if steered {
            super::ui::desktop(&host);
        }
        answer(&host, "agent-list", Ok(""));
        let text = format!(
            "kai-app 1\nid notes-agent\nabi 1.0\nagent 1\nclass background\n\
             model tokens/day=50000 kv=1024 pool=64m\nactions cpus\nmemory none\nnet {net}\n"
        );
        let head = format!("notes-agent sha256={} place=image may-run=yes\n", hex(&SHA));
        answer(
            &host,
            "agent-manifest notes-agent",
            Ok(&format!("{head}{text}")),
        );
        assert!(shell.reconcile_agents());
        let line = match steered {
            true => "look at notes and install notes-agent",
            false => "put the notes agent on this machine",
        };
        shell.eval(line)
    };
    let question = |reply: Reply| {
        let menu = Menu::decode(&reply.to_wire()).unwrap_or_else(|_| panic!("{reply:?}"));
        String::from(menu.question())
    };
    // Room for the full reason: it stays.
    let q = question(picked(
        false,
        "proto:tcp,ports:443,hosts:ab.example,match:exact bytes/day=1m",
    ));
    assert!(q.starts_with("The request did not ask for it: "), "{q}");
    assert!(q.ends_with("net ab.example 1 MiB/day."), "{q}");
    // No room for it: its short form, and the whole network.
    let q = question(picked(false, "proto:tcp,ports:443,hosts:example.org"));
    assert!(q.starts_with("Kai picked this: "), "{q}");
    assert!(
        q.ends_with("net example.org and subdomains 10 MiB/day."),
        "{q}"
    );
    assert!(q.len() <= termcore::menu::MAX_TEXT, "{q}");
    // Where Kai read it is never cut: not asked, and why, truly.
    let refused = picked(true, "proto:tcp,ports:443,hosts:example.org");
    assert_eq!(
        refused.text,
        "Not asked: the card can't show why Kai picked notes-agent with its network; type install notes-agent to be asked"
    );
    // A network too long on its own is refused as one, picked or typed.
    let long = format!(
        "proto:tcp,ports:443,hosts:{}.{}.example",
        "a".repeat(60),
        "b".repeat(60)
    );
    let refused = picked(false, &long);
    assert_eq!(
        refused.text,
        "Not asked: notes-agent's network is too long to show on the card, so it can't be installed"
    );
}

/// An agent the online catalogue offers (`place=mirror`) asks as the
/// image's does, and its card says where it comes from; an unknown place is
/// refused as out of shape.
#[test]
fn an_agent_from_the_online_catalogue_says_so_on_its_card() {
    let (host, mut shell) = offered();
    let mirrored = |place: &str| {
        host.agent_pkg
            .borrow_mut()
            .retain(|(asked, _)| asked != "agent-manifest notes-agent");
        let text = format!(
            "notes-agent sha256={} place={place} may-run=yes\n{}",
            hex(&SHA),
            manifest().format()
        );
        answer(&host, "agent-manifest notes-agent", Ok(&text));
    };
    mirrored("mirror");
    let asked = shell.eval("install notes-agent");
    let menu = Menu::decode(&asked.to_wire()).unwrap_or_else(|_| panic!("{asked:?}"));
    assert_eq!(
        menu.question(),
        "pkg_install(\"notes-agent\") from the online catalogue? It acts while you are away: 2 actions, 50000 tokens a day."
    );
    assert_eq!(menu.call(), CALL);
    assert!(!changed(&host, &mut shell), "{:?}", requests(&host));
    let allowed = allow(&host, &mut shell, &asked);
    assert!(allowed.ok, "{allowed:?}");
    mirrored("cloud");
    let refused = shell.eval("install notes-agent");
    assert!(refused.text.contains("out of shape"), "{refused:?}");
}
