//! Removing a packaged agent and undoing its install or remove (agents plan
//! P4c-3): the revoke comes first, its memories go to the trash for 10
//! minutes, and an undo brings the same package back under a new badge.

use super::agentinstall::{SHA, allow, answer, hex, offered, offers, requests};
use super::agentstep::{CPUS, manifest, step};
use super::memory::{TEN_MINUTES_NS, on_disk, with_memory};
use super::*;
use crate::undo::{Inverse, Name, inverse_word, parse_inverse};

pub(super) const REMOVED: &str = "generation 4 from 3; nothing was running";

/// A shell with `notes-agent` installed from its card at badge 5, as
/// generation 3 from 2, and `pkg` ready to remove it as generation 4.
pub(super) fn installed() -> (Rc<FakeHost>, Shell) {
    let (host, mut shell) = offered();
    let asked = shell.eval("install notes-agent");
    assert!(allow(&host, &mut shell, &asked).ok);
    answer(&host, "agent-remove notes-agent", Ok(REMOVED));
    (host, shell)
}

/// `pkg`'s manifest answer for `notes-agent` at `place`.
pub(super) fn holds(host: &FakeHost, place: &str) {
    let text = format!(
        "notes-agent sha256={} place={place} may-run=yes\n{}",
        hex(&SHA),
        manifest().format()
    );
    host.agent_pkg
        .borrow_mut()
        .retain(|(a, _)| a != "agent-manifest notes-agent");
    answer(host, "agent-manifest notes-agent", Ok(&text));
}

/// Where in `host`'s requests `request` was first made.
fn at(host: &FakeHost, request: &str) -> usize {
    let requests = requests(host);
    requests
        .iter()
        .position(|r| r == request)
        .unwrap_or_else(|| panic!("{request:?} not in {requests:?}"))
}

/// The remove revokes first (roster, file, llm), then has `pkg` stop it; the
/// door refuses its badge at once.
#[test]
fn a_remove_revokes_then_stops() {
    let (host, mut shell) = installed();
    let removed = shell.eval("remove notes-agent");
    assert!(removed.ok, "{removed:?}");
    assert_eq!(
        removed.text,
        "Removed agent notes-agent: it is stopped at the door. undo"
    );
    assert!(shell.roster_mut().by_name("notes-agent").is_none());
    assert_eq!(
        host.agents_file.borrow().as_deref(),
        Some("kai-agents 1\nnext 6\n")
    );
    assert!(at(&host, "llm agent-retire 5") < at(&host, "pkg agent-remove notes-agent"));
    assert!(step(&mut shell, 5, CPUS).starts_with("err"));
}

/// Undo of a remove: the same package again, under a new badge, minted and
/// saved first, llm told, switched back, then run.
#[test]
fn undo_of_a_remove_brings_the_same_package_back_under_a_new_badge() {
    let (host, mut shell) = installed();
    assert!(shell.eval("remove notes-agent").ok);
    answer(&host, "switch-back 3 4", Ok("generation 5"));
    answer(
        &host,
        "agent-run notes-agent badge=6",
        Ok("notes-agent as p-1"),
    );
    let back = shell.eval("undo");
    assert!(back.ok, "{back:?}");
    assert_eq!(
        shell
            .roster_mut()
            .by_name("notes-agent")
            .unwrap()
            .id()
            .badge(),
        6
    );
    let file = format!("kai-agents 1\nnext 7\nagent 6 notes-agent {}\n", hex(&SHA));
    assert_eq!(host.agents_file.borrow().as_deref(), Some(file.as_str()));
    let add = format!("llm agent-add 6\n{}", manifest().format());
    assert!(at(&host, &add) < at(&host, "pkg switch-back 3 4"));
    assert!(at(&host, "pkg switch-back 3 4") < at(&host, "pkg agent-run notes-agent badge=6"));
    // Its redo is a line of its own.
    let redo = shell.eval("undo");
    assert!(
        !redo.ok && redo.text.contains("`remove notes-agent`"),
        "{redo:?}"
    );
}

/// Only the same package comes back.
#[test]
fn undo_of_a_remove_refuses_another_package() {
    let (host, mut shell) = installed();
    assert!(shell.eval("remove notes-agent").ok);
    offers(&host, &[1; 32], "yes");
    let back = shell.eval("undo");
    // Kept, not failed: asking again would find the same (r250).
    assert!(
        !back.ok && back.text.contains("another package") && !back.text.contains("try undo again"),
        "{back:?}"
    );
    assert!(shell.roster_mut().by_name("notes-agent").is_none());
    assert!(!requests(&host).iter().any(|r| r.contains("switch-back")));
}

/// Undo of an install: the revoke, then the switch back; its redo asks
/// again as an install of its own.
#[test]
fn undo_of_an_install_revokes_and_switches_back() {
    let (host, mut shell) = installed();
    answer(&host, "switch-back 2 3", Ok("generation 4"));
    let undone = shell.eval("undo");
    assert!(undone.ok, "{undone:?}");
    assert!(shell.roster_mut().by_name("notes-agent").is_none());
    assert!(at(&host, "llm agent-retire 5") < at(&host, "pkg switch-back 2 3"));
    let redo = shell.eval("undo");
    assert!(
        !redo.ok && redo.text.contains("`install notes-agent`"),
        "{redo:?}"
    );
}

/// A remove `pkg` does not make leaves the revoke standing, says it may
/// still run, and is asked again until `pkg` makes it.
#[test]
fn a_remove_pkg_refuses_fails_closed_and_is_asked_again() {
    let (host, mut shell) = installed();
    host.agent_pkg
        .borrow_mut()
        .retain(|(a, _)| a != "agent-remove notes-agent");
    answer(&host, "agent-remove notes-agent", Err("the disk is full"));
    holds(&host, "installed");
    let removed = shell.eval("remove notes-agent");
    assert!(removed.text.contains("may still run"), "{removed:?}");
    assert!(shell.roster_mut().by_name("notes-agent").is_none());
    shell.retry_badges();
    host.agent_pkg
        .borrow_mut()
        .retain(|(a, _)| a != "agent-remove notes-agent");
    answer(&host, "agent-remove notes-agent", Ok(REMOVED));
    shell.retry_badges();
    shell.retry_badges();
    let asks = requests(&host)
        .iter()
        .filter(|r| *r == "pkg agent-remove notes-agent")
        .count();
    assert_eq!(asks, 3, "asked again until made, then no more");
}

/// An agent's own step may not remove an agent.
#[test]
fn an_agent_may_not_remove_an_agent() {
    let (_, mut shell) = installed();
    let text = "kai-app 1\nid helper\nabi 1.0\nagent 1\nclass background\n\
        model tokens/day=50000 kv=1024 pool=64m\nactions pkg_remove\nmemory none\nnet none\n";
    let helper = kaiagent::Manifest::parse(text).unwrap();
    let badge = u64::from(shell.roster_mut().install(helper).unwrap().badge());
    let call = r#"{"name":"pkg_remove","arguments":{"name":"notes-agent"}}"#;
    let wire = step(&mut shell, badge, call);
    assert!(wire.contains("may not install or remove agents"), "{wire}");
    assert!(shell.roster_mut().by_name("notes-agent").is_some());
}

/// Its memories go to the trash with the remove; undo within 10 minutes
/// brings them back with it, and after them says they are gone.
#[test]
fn a_removed_agents_memories_come_back_with_undo_for_ten_minutes() {
    for late in [false, true] {
        let (host, mut shell) = with_memory("my sister is Ana");
        let text = "kai-app 1\nid notes-agent\nabi 1.0\nagent 1\nclass background\n\
            model tokens/day=50000 kv=1024 pool=64m\nactions memory_remember\n\
            memory read write\nnet none\n";
        answer(&host, "agent-list", Ok(""));
        assert!(shell.reconcile_agents());
        let notes = kaiagent::Manifest::parse(text).unwrap();
        let badge = u64::from(shell.install_agent(notes, SHA).unwrap().badge());
        let remember =
            r#"{"name":"memory_remember","arguments":{"text":"the notes folder is tidy"}}"#;
        assert!(step(&mut shell, badge, remember).starts_with("ok"));
        answer(&host, "agent-remove notes-agent", Ok(REMOVED));
        let removed = shell.eval("remove notes-agent");
        assert!(removed.text.contains("its 1 memories"), "{removed:?}");
        assert!(!on_disk(&host).contains("notes folder"));
        let offer = format!(
            "notes-agent sha256={} place=image may-run=yes\n{text}",
            hex(&SHA)
        );
        answer(&host, "agent-manifest notes-agent", Ok(&offer));
        answer(&host, "switch-back 3 4", Ok("generation 5"));
        if late {
            host.clock.set(host.clock.get() + TEN_MINUTES_NS);
        }
        let back = shell.eval("undo");
        assert!(
            shell.roster_mut().by_name("notes-agent").is_some(),
            "{back:?}"
        );
        assert_eq!(on_disk(&host).contains("notes folder"), !late, "{back:?}");
        if late {
            assert!(back.text.contains("gone for good"), "{back:?}");
        }
    }
}

/// An agent kept installed but not restored this start is removed from
/// `pkg` and the file.
#[test]
fn a_kept_agent_is_removed_from_pkg_and_the_file() {
    let host = FakeHost::new();
    let text = format!("kai-agents 1\nnext 7\nagent 6 notes-agent {}\n", hex(&SHA));
    *host.agents_file.borrow_mut() = Some(text);
    answer(
        &host,
        "agent-list",
        Ok(&format!("\nnotes-agent {}", hex(&SHA))),
    );
    answer(&host, "agent-remove notes-agent", Ok(REMOVED));
    let mut shell = shell(&host);
    assert!(shell.reconcile_agents());
    assert!(shell.eval("remove notes-agent").ok);
    assert_eq!(
        host.agents_file.borrow().as_deref(),
        Some("kai-agents 1\nnext 7\n")
    );
}

/// The inverse reads back from the log as it was written.
#[test]
fn an_agents_inverse_reads_back() {
    let inverse = Inverse::Agent {
        name: Name::new("notes-agent").unwrap(),
        badge: 5,
        sha: SHA,
        from: 4,
        to: 3,
        removed: true,
    };
    let word = inverse_word(Some(inverse));
    assert_eq!(parse_inverse(&word), Some(Some(inverse)));
}

/// An undo of a remove whose switch back fails takes its new badge back.
#[test]
fn a_failed_undo_of_a_remove_takes_its_new_badge_back() {
    let (host, mut shell) = installed();
    assert!(shell.eval("remove notes-agent").ok);
    answer(
        &host,
        "switch-back 3 4",
        Err("generation 5 is current, not 4"),
    );
    let back = shell.eval("undo");
    assert!(!back.ok, "{back:?}");
    assert!(shell.roster_mut().by_name("notes-agent").is_none());
    assert!(requests(&host).contains(&String::from("llm agent-retire 6")));
    assert_eq!(
        host.agents_file.borrow().as_deref(),
        Some("kai-agents 1\nnext 7\n")
    );
}

/// r242's rule: a remove whose answer is lost is settled by asking pkg once;
/// one pkg no longer holds was removed, and is not asked for again.
#[test]
fn a_remove_whose_answer_is_lost_is_settled_from_what_pkg_holds() {
    let (host, mut shell) = installed();
    host.agent_pkg
        .borrow_mut()
        .retain(|(a, _)| a != "agent-remove notes-agent");
    answer(
        &host,
        "agent-remove notes-agent",
        Err(super::fake_agents::SILENT),
    );
    holds(&host, "image");
    let removed = shell.eval("remove notes-agent");
    assert!(
        removed.ok && !removed.text.contains("may still run"),
        "{removed:?}"
    );
    shell.retry_badges();
    let asks = requests(&host)
        .iter()
        .filter(|r| *r == "pkg agent-remove notes-agent")
        .count();
    assert_eq!(asks, 1, "settled: not asked again");
}

/// A remove asked again that pkg says it cannot make, since it no longer
/// holds the agent, is done: not asked for again.
#[test]
fn a_retried_remove_ends_once_pkg_no_longer_holds_it() {
    let (host, mut shell) = installed();
    host.agent_pkg
        .borrow_mut()
        .retain(|(a, _)| a != "agent-remove notes-agent");
    answer(&host, "agent-remove notes-agent", Err("the disk is full"));
    holds(&host, "installed");
    assert!(
        shell
            .eval("remove notes-agent")
            .text
            .contains("may still run")
    );
    host.agent_pkg
        .borrow_mut()
        .retain(|(a, _)| a != "agent-remove notes-agent");
    answer(
        &host,
        "agent-remove notes-agent",
        Err("notes-agent is not an installed agent"),
    );
    holds(&host, "image");
    shell.retry_badges();
    shell.retry_badges();
    let asks = requests(&host)
        .iter()
        .filter(|r| *r == "pkg agent-remove notes-agent")
        .count();
    assert_eq!(asks, 2);
}

/// An agent installed from the online catalogue, whose offer its install
/// took, comes back with the undo of its remove: from the package the store
/// still holds at its sha256 (`place=stored`), with nothing fetched.
#[test]
fn undo_of_a_remove_brings_back_an_agent_whose_offer_was_taken() {
    let (host, mut shell) = offered();
    holds(&host, "mirror");
    let asked = shell.eval("install notes-agent");
    assert!(allow(&host, &mut shell, &asked).ok);
    // The offer is gone: pkg no longer offers notes-agent by name alone.
    host.agent_pkg
        .borrow_mut()
        .retain(|(a, _)| a != "agent-manifest notes-agent");
    answer(&host, "agent-remove notes-agent", Ok(REMOVED));
    assert!(shell.eval("remove notes-agent").ok);
    let at_sha = format!("agent-manifest notes-agent sha256={}", hex(&SHA));
    let stored = format!(
        "notes-agent sha256={} place=stored may-run=yes\n{}",
        hex(&SHA),
        manifest().format()
    );
    answer(&host, &at_sha, Ok(&stored));
    answer(&host, "switch-back 3 4", Ok("generation 5"));
    answer(
        &host,
        "agent-run notes-agent badge=6",
        Ok("notes-agent as p-1"),
    );
    let back = shell.eval("undo");
    assert!(back.ok, "{back:?}");
    assert!(shell.roster_mut().by_name("notes-agent").is_some());
    assert!(at(&host, &format!("pkg {at_sha}")) < at(&host, "pkg switch-back 3 4"));
}
