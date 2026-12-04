//! r250 on P4c-3: who may bring a removed agent back, what becomes of its
//! memories on every path, and how a lost or stale answer is settled.

use super::agentinstall::{SHA, allow, answer, hex, requests};
use super::agentremove::{REMOVED, holds, installed};
use super::agentstep::step;
use super::memory::{in_trash, on_disk, with_memory};
use super::*;

/// An agent that may remember.
pub(super) const MEMORY_AGENT: &str = "kai-app 1\nid notes-agent\nabi 1.0\nagent 1\nclass background\n\
    model tokens/day=50000 kv=1024 pool=64m\nactions memory_remember memory_forget\n\
    memory read write\nnet none\n";
pub(super) const REMEMBER: &str =
    r#"{"name":"memory_remember","arguments":{"text":"the notes folder is tidy"}}"#;
/// Kai's own `undo`, as the act model calls it.
const KAI_UNDO: &str = r#"{"name":"undo","arguments":{"steps":1}}"#;

/// A shell with the person's memory and `notes-agent` installed from its
/// card at badge 5 (generation 3 from 2), holding one memory of its own;
/// `pkg` removes it as generation 4.
pub(super) fn remembering() -> (Rc<FakeHost>, Shell) {
    let (host, mut shell) = with_memory("my sister is Ana");
    answer(&host, "agent-list", Ok(""));
    let offer = format!(
        "notes-agent sha256={} place=image may-run=yes\n{MEMORY_AGENT}",
        hex(&SHA)
    );
    answer(&host, "agent-manifest notes-agent", Ok(&offer));
    let install = format!("agent-install notes-agent sha256={} badge=5", hex(&SHA));
    answer(
        &host,
        &install,
        Ok("notes-agent generation 3 from 2 as p-0a1b2c3d4e5f"),
    );
    assert!(shell.reconcile_agents());
    let asked = shell.eval("install notes-agent");
    assert!(allow(&host, &mut shell, &asked).ok);
    assert!(step(&mut shell, 5, REMEMBER).starts_with("ok"));
    assert!(on_disk(&host).contains("notes folder"));
    answer(&host, "agent-remove notes-agent", Ok(REMOVED));
    (host, shell)
}

/// Kai calls `undo` next.
pub(super) fn kai_undoes(host: &FakeHost) {
    let call = llmproto::act::parse(KAI_UNDO).unwrap();
    host.calls.borrow_mut().push_back(Ok(call));
}

/// `pkg`'s next answer to `request` is `said`, whatever it said before.
pub(super) fn now_says(host: &FakeHost, request: &str, said: Result<&str, &str>) {
    host.agent_pkg.borrow_mut().retain(|(a, _)| a != request);
    answer(host, request, said);
}

/// 1: Kai's own `undo` never brings a removed agent back; the person's
/// typed `undo` does.
#[test]
fn the_models_undo_never_brings_a_removed_agent_back() {
    let (host, mut shell) = installed();
    assert!(shell.eval("remove notes-agent").ok);
    answer(&host, "switch-back 3 4", Ok("generation 5"));
    answer(
        &host,
        "agent-run notes-agent badge=6",
        Ok("notes-agent as p-1"),
    );
    kai_undoes(&host);
    let refused = shell.eval("put it back please");
    assert!(
        !refused.ok && refused.text.contains("only you may undo"),
        "{refused:?}"
    );
    assert!(shell.roster_mut().by_name("notes-agent").is_none());
    assert!(!requests(&host).iter().any(|r| r.contains("switch-back")));
    assert!(shell.eval("undo").ok);
    assert!(shell.roster_mut().by_name("notes-agent").is_some());
}

/// 2: a remove marks the name retired, and one `pkg` refused has no undo,
/// so its memories never come back without their agent.
#[test]
fn a_remove_marks_its_name_retired_and_a_refused_one_has_no_undo() {
    let (host, mut shell) = remembering();
    now_says(&host, "agent-remove notes-agent", Err("the disk is full"));
    let removed = shell.eval("remove notes-agent");
    assert!(removed.text.contains("may still run"), "{removed:?}");
    assert!(
        shell
            .retired()
            .unwrap()
            .iter()
            .any(|(n, _)| n == "notes-agent")
    );
    let entry = shell.log.entries().last().unwrap();
    assert!(!entry.live(), "{}", shell.log.text());
    assert!(
        entry
            .changes
            .iter()
            .any(|c| c.action == "pkg_remove" && c.inverse.is_none())
    );
}

/// 3: a kept agent's remove takes its memories for good, and llm retires
/// the badge `keep_unsettled` left live there.
#[test]
fn a_kept_agents_remove_takes_its_memories_and_retires_its_badge() {
    let (host, mut shell) = remembering();
    let agent = shell.roster_mut().by_name("notes-agent").unwrap().id();
    shell.keep_unsettled(agent, SHA);
    let removed = shell.eval("remove notes-agent");
    assert!(removed.ok, "{removed:?}");
    assert!(!on_disk(&host).contains("notes folder"));
    assert!(!in_trash(&host).contains("notes folder"));
    assert!(requests(&host).contains(&String::from("llm agent-retire 5")));
}

/// 4: a redo of an undone remove is refused whole: the memories it brought
/// back stay.
#[test]
fn a_refused_redo_of_an_undone_remove_keeps_its_memories() {
    let (host, mut shell) = remembering();
    assert!(shell.eval("remove notes-agent").ok);
    assert!(!on_disk(&host).contains("notes folder"));
    answer(&host, "switch-back 3 4", Ok("generation 5"));
    answer(
        &host,
        "agent-run notes-agent badge=6",
        Ok("notes-agent as p-1"),
    );
    let back = shell.eval("undo");
    assert!(on_disk(&host).contains("notes folder"), "{back:?}");
    let redo = shell.eval("undo");
    assert!(!redo.ok && redo.text.contains("`remove notes-agent`"));
    // r251: a bare `undo` is told how to reach an older entry.
    assert!(redo.text.contains("name it: undo <number>"), "{redo:?}");
    assert!(on_disk(&host).contains("notes folder"), "{redo:?}");
}

/// 5: undo of an install whose agent holds memories asks first, with the
/// count, and Kai's own `undo` is refused it.
#[test]
fn undo_of_an_install_with_memories_asks_and_kai_may_not() {
    let (host, mut shell) = remembering();
    // The install is the newest entry undo reaches: the agent's own
    // remember is put out of the way.
    for entry in shell.log.entries_mut() {
        if entry.agent.as_str() == "notes-agent" {
            entry.changes.iter_mut().for_each(|c| c.inverse = None);
        }
    }
    kai_undoes(&host);
    let refused = shell.eval("take that back");
    assert!(
        !refused.ok && refused.text.contains("only you may undo"),
        "{refused:?}"
    );
    answer(&host, "switch-back 2 3", Ok("generation 4"));
    let asked = shell.eval("undo");
    assert!(
        asked.text.contains("its 1 memories go for good") && asked.text.ends_with("y/n"),
        "{asked:?}"
    );
    assert!(shell.roster_mut().by_name("notes-agent").is_some());
    assert!(shell.eval("y").ok);
    assert!(shell.roster_mut().by_name("notes-agent").is_none());
}

/// 6: a lost `switch-back` answer on undo of a remove is settled by asking
/// `pkg` once: it holds the same package, so the agent runs.
#[test]
fn a_lost_switch_back_on_undo_of_a_remove_is_settled_from_pkg() {
    let (host, mut shell) = installed();
    assert!(shell.eval("remove notes-agent").ok);
    answer(&host, "switch-back 3 4", Err(super::fake_agents::SILENT));
    answer(
        &host,
        "agent-run notes-agent badge=6",
        Ok("notes-agent as p-1"),
    );
    // Offered at the undo's first look; installed at the settling one.
    holds(&host, "installed");
    let first = format!(
        "notes-agent sha256={} place=image may-run=yes\n{}",
        hex(&SHA),
        super::agentstep::manifest().format()
    );
    host.agent_pkg_once
        .borrow_mut()
        .push((String::from("agent-manifest notes-agent"), Ok(first)));
    let back = shell.eval("undo");
    assert!(back.ok, "{back:?}");
    assert!(shell.roster_mut().by_name("notes-agent").is_some());
    assert!(requests(&host).contains(&String::from("pkg agent-run notes-agent badge=6")));
}

/// 7: a remove with no undo does not promise one for its memories.
#[test]
fn a_remove_with_no_undo_says_its_memories_go_for_good() {
    let (host, mut shell) = remembering();
    now_says(&host, "agent-remove notes-agent", Err("the disk is full"));
    let removed = shell.eval("remove notes-agent");
    assert!(
        removed
            .text
            .contains("its 1 memories go for good in 10 minutes")
            && !removed.text.contains("undo brings back"),
        "{removed:?}"
    );
}

/// 8: memories that cannot be read stay, and the person is told.
#[test]
fn a_remove_whose_memories_cannot_be_read_says_so() {
    let (host, mut shell) = remembering();
    host.memory_unread.set(true);
    assert!(shell.eval("remove notes-agent").ok);
    assert!(
        shell
            .notices
            .iter()
            .any(|n| n.contains("memories could not be read")),
        "{:?}",
        shell.notices
    );
}

/// 9: a kept agent's remove whose answer is lost is settled by asking `pkg`
/// once: it no longer holds it, so the file drops it.
#[test]
fn a_kept_agents_lost_remove_is_settled_from_pkg() {
    let (host, mut shell) = remembering();
    let agent = shell.roster_mut().by_name("notes-agent").unwrap().id();
    shell.keep_unsettled(agent, SHA);
    now_says(
        &host,
        "agent-remove notes-agent",
        Err(super::fake_agents::SILENT),
    );
    now_says(
        &host,
        "agent-manifest notes-agent",
        Err("no agent called notes-agent is installed or offered"),
    );
    assert!(shell.eval("remove notes-agent").ok);
    assert!(shell.badges.kept.is_empty());
    assert_eq!(
        host.agents_file.borrow().as_deref(),
        Some("kai-agents 1\nnext 6\n")
    );
}

/// 10: a remove still asked of `pkg` never takes away a later install of
/// the name: the install drops it, and a stale one is dropped too.
#[test]
fn a_stale_remove_never_takes_a_later_install() {
    let (host, mut shell) = installed();
    now_says(&host, "agent-remove notes-agent", Err("the disk is full"));
    holds(&host, "installed");
    assert!(
        shell
            .eval("remove notes-agent")
            .text
            .contains("may still run")
    );
    let notes = super::agentstep::manifest();
    shell.install_agent(notes, SHA).unwrap();
    assert!(shell.badges.unremoved.is_empty());
    shell.badges.unremoved.push(String::from("notes-agent"));
    shell.retry_badges();
    let asks = requests(&host)
        .iter()
        .filter(|r| *r == "pkg agent-remove notes-agent")
        .count();
    assert_eq!(asks, 1, "the stale remove is not asked again");
}
